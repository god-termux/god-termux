// Modified for gpui-pre (snapshot of zed@d2a4fb6): adapt device queues and sRGB detection to wgpu 30.0.1.
use anyhow::{Context as _, Result};
use etagere::{BucketedAtlasAllocator, size2};
use gpui::{
    AtlasBackend, AtlasKey, AtlasState, AtlasTextureId, AtlasTextureKind, AtlasTextureList,
    AtlasTile, Bounds, DevicePixels, PlatformAtlas, Point, Size,
};
use parking_lot::Mutex;
use std::{borrow::Cow, ops, sync::Arc};

use crate::WgpuContext;

fn device_size_to_etagere(size: Size<DevicePixels>) -> etagere::Size {
    size2(size.width.0, size.height.0)
}

fn etagere_point_to_device(point: etagere::Point) -> Point<DevicePixels> {
    Point {
        x: DevicePixels(point.x),
        y: DevicePixels(point.y),
    }
}

pub struct WgpuAtlas(Mutex<AtlasState<WgpuAtlasTextures>>);

struct PendingUpload {
    id: AtlasTextureId,
    bounds: Bounds<DevicePixels>,
    data: Vec<u8>,
}

struct WgpuAtlasTextures {
    /// Empty between [`WgpuAtlas::release`] and the next device.
    gpu: Option<(Arc<wgpu::Device>, Arc<wgpu::Queue>)>,
    max_texture_size: u32,
    color_texture_format: wgpu::TextureFormat,
    storage: WgpuAtlasStorage,
    pending_uploads: Vec<PendingUpload>,
    /// Кадр в чужой видеопамяти для картинки, которую сейчас добавляют.
    #[cfg(target_os = "android")]
    external: Option<Arc<crate::external::ExternalFrame>>,
    #[cfg(target_os = "android")]
    pending_external: Vec<(AtlasTile, Arc<crate::external::ExternalFrame>)>,
    #[cfg(target_os = "android")]
    importer: crate::external::Importer,
    next_texture_generation: u64,
    content_epoch: u64,
}

pub struct WgpuTextureInfo {
    pub view: wgpu::TextureView,
    /// Distinguishes new textures that reuse an [`AtlasTextureId`].
    pub generation: u64,
}

impl WgpuAtlas {
    pub fn new(
        device: Arc<wgpu::Device>,
        queue: Arc<wgpu::Queue>,
        color_texture_format: wgpu::TextureFormat,
    ) -> Self {
        let max_texture_size = device.limits().max_texture_dimension_2d;
        WgpuAtlas(Mutex::new(AtlasState::new(WgpuAtlasTextures {
            gpu: Some((device, queue)),
            max_texture_size,
            color_texture_format,
            storage: WgpuAtlasStorage::default(),
            pending_uploads: Vec::new(),
            #[cfg(target_os = "android")]
            external: None,
            #[cfg(target_os = "android")]
            pending_external: Vec::new(),
            #[cfg(target_os = "android")]
            importer: Default::default(),
            next_texture_generation: 0,
            content_epoch: 0,
        })))
    }

    pub fn from_context(context: &WgpuContext) -> Self {
        Self::new(
            context.device.clone(),
            context.queue.clone(),
            context.color_texture_format(),
        )
    }

    pub(crate) fn content_epoch(&self) -> u64 {
        self.0.lock().backend.content_epoch
    }

    pub fn before_frame(&self) {
        let mut lock = self.0.lock();
        lock.backend.flush_uploads();
    }

    /// Returns the view backing `id`, or `None` once every tile in it has been
    /// removed. A scene can still reference such a texture when a cached view
    /// replays a paint from before the image was dropped, so callers must skip
    /// those sprites rather than assume the texture exists.
    pub fn get_texture_info(&self, id: AtlasTextureId) -> Option<WgpuTextureInfo> {
        let lock = self.0.lock();
        let texture = lock.backend.storage.get(id)?;
        Some(WgpuTextureInfo {
            view: texture.view.clone(),
            generation: texture.generation,
        })
    }

    /// Clears all cached textures and tiles, forcing them to be recreated.
    /// Use this for incremental recovery when the device is still valid.
    pub fn clear(&self) {
        self.0.lock().clear(|textures| {
            textures.content_epoch = textures.content_epoch.wrapping_add(1);
            textures.storage = WgpuAtlasStorage::default();
            textures.pending_uploads.clear();
            #[cfg(target_os = "android")]
            textures.pending_external.clear();
        });
    }

    /// Lets go of the device and everything on it. Until [`Self::handle_device_lost`] gives a
    /// new one, tiles cannot be added.
    pub(crate) fn release(&self) {
        self.0.lock().clear(|textures| {
            textures.content_epoch = textures.content_epoch.wrapping_add(1);
            textures.storage = WgpuAtlasStorage::default();
            textures.pending_uploads.clear();
            #[cfg(target_os = "android")]
            {
                textures.pending_external.clear();
                textures.importer = Default::default();
            }
            textures.gpu = None;
        });
    }

    /// Handles device lost by clearing all textures and cached tiles.
    /// The atlas will lazily recreate textures as needed on subsequent frames.
    pub fn handle_device_lost(&self, context: &WgpuContext) {
        self.0.lock().clear(|textures| {
            textures.content_epoch = textures.content_epoch.wrapping_add(1);
            textures.gpu = Some((context.device.clone(), context.queue.clone()));
            textures.color_texture_format = context.color_texture_format();
            textures.storage = WgpuAtlasStorage::default();
            textures.pending_uploads.clear();
            #[cfg(target_os = "android")]
            {
                textures.pending_external.clear();
                textures.importer = Default::default();
            }
        });
    }
}

impl PlatformAtlas for WgpuAtlas {
    fn get_or_insert_with<'a>(
        &self,
        key: AtlasKey,
        build: &mut dyn FnMut() -> Result<Option<(Size<DevicePixels>, Cow<'a, [u8]>)>>,
    ) -> Result<Option<AtlasTile>> {
        let mut lock = self.0.lock();
        #[cfg(target_os = "android")]
        if let AtlasKey::Image(params) = &key
            && let Some(frame) = crate::external::find(params.image_id)
        {
            let size = Size {
                width: DevicePixels(frame.crop.2 as i32),
                height: DevicePixels(frame.crop.3 as i32),
            };
            lock.backend.external = Some(frame);
            let tile = lock.get_or_insert_with(key, &mut || Ok(Some((size, Cow::Borrowed(&[])))));
            lock.backend.external = None;
            return tile;
        }
        lock.get_or_insert_with(key, build)
    }

    fn remove(&self, key: &AtlasKey) {
        self.0.lock().remove(key);
    }
}

impl AtlasBackend for WgpuAtlasTextures {
    fn insert(
        &mut self,
        kind: AtlasTextureKind,
        size: Size<DevicePixels>,
        bytes: &[u8],
    ) -> Result<AtlasTile> {
        let tile = self.allocate(size, kind).context("failed to allocate")?;
        self.content_epoch = self.content_epoch.wrapping_add(1);
        #[cfg(target_os = "android")]
        if let Some(frame) = self.external.take() {
            self.pending_external.push((tile, frame));
            return Ok(tile);
        }
        self.upload_texture(tile.texture_id, tile.bounds, bytes);
        Ok(tile)
    }

    fn remove(&mut self, tile: AtlasTile) {
        self.content_epoch = self.content_epoch.wrapping_add(1);
        let id = tile.texture_id;
        let Some(texture_slot) = self.storage[id.kind].textures.get_mut(id.index as usize) else {
            return;
        };

        // Its place may go to another image before the next flush.
        #[cfg(target_os = "android")]
        self.pending_external
            .retain(|(pending, _)| (pending.texture_id, pending.tile_id) != (tile.texture_id, tile.tile_id));

        if let Some(mut texture) = texture_slot.take() {
            texture.allocator.deallocate(tile.tile_id.into());
            texture.decrement_ref_count();
            if texture.is_unreferenced() {
                self.pending_uploads
                    .retain(|upload| upload.id != texture.id);
                self.storage[id.kind]
                    .free_list
                    .push(texture.id.index as usize);
            } else {
                *texture_slot = Some(texture);
            }
        }
    }
}

impl WgpuAtlasTextures {
    fn allocate(
        &mut self,
        size: Size<DevicePixels>,
        texture_kind: AtlasTextureKind,
    ) -> Option<AtlasTile> {
        {
            #[cfg(target_os = "android")]
            let external = self.external.is_some();
            #[cfg(not(target_os = "android"))]
            let external = false;
            let textures = &mut self.storage[texture_kind];

            if let Some(tile) = textures
                .iter_mut()
                .rev()
                .filter(|texture| !external || texture.is_drawable())
                .find_map(|texture| texture.allocate(size))
            {
                return Some(tile);
            }
        }

        let (device, _) = self.gpu.clone()?;
        let texture = self.push_texture(&device, size, texture_kind);
        texture.allocate(size)
    }

    fn push_texture(
        &mut self,
        device: &wgpu::Device,
        min_size: Size<DevicePixels>,
        kind: AtlasTextureKind,
    ) -> &mut WgpuAtlasTexture {
        const DEFAULT_ATLAS_SIZE: Size<DevicePixels> = Size {
            width: DevicePixels(1024),
            height: DevicePixels(1024),
        };
        let max_texture_size = self.max_texture_size as i32;
        let max_atlas_size = Size {
            width: DevicePixels(max_texture_size),
            height: DevicePixels(max_texture_size),
        };

        let size = min_size.min(&max_atlas_size).max(&DEFAULT_ATLAS_SIZE);
        let format = match kind {
            AtlasTextureKind::Monochrome => wgpu::TextureFormat::R8Unorm,
            AtlasTextureKind::Subpixel | AtlasTextureKind::Polychrome => self.color_texture_format,
        };

        let mut usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST;
        #[cfg(target_os = "android")]
        if self.external.is_some() {
            usage |= wgpu::TextureUsages::RENDER_ATTACHMENT;
        }
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("atlas"),
            size: wgpu::Extent3d {
                width: size.width.0 as u32,
                height: size.height.0 as u32,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        });

        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

        let texture_list = &mut self.storage[kind];
        let index = texture_list.free_list.pop();
        let generation = self.next_texture_generation;
        self.next_texture_generation = self.next_texture_generation.wrapping_add(1);

        let atlas_texture = WgpuAtlasTexture {
            id: AtlasTextureId {
                index: index.unwrap_or(texture_list.textures.len()) as u32,
                kind,
            },
            generation,
            allocator: BucketedAtlasAllocator::new(device_size_to_etagere(size)),
            format,
            texture,
            view,
            live_atlas_keys: 0,
        };

        if let Some(ix) = index {
            texture_list.textures[ix] = Some(atlas_texture);
            texture_list
                .textures
                .get_mut(ix)
                .and_then(|t| t.as_mut())
                .expect("texture must exist")
        } else {
            texture_list.textures.push(Some(atlas_texture));
            texture_list
                .textures
                .last_mut()
                .and_then(|t| t.as_mut())
                .expect("texture must exist")
        }
    }

    fn upload_texture(&mut self, id: AtlasTextureId, bounds: Bounds<DevicePixels>, bytes: &[u8]) {
        let data = self
            .storage
            .get(id)
            .map(|texture| upload_data(bytes, texture.format, id.kind))
            .unwrap_or_else(|| bytes.to_vec());

        self.pending_uploads
            .push(PendingUpload { id, bounds, data });
    }

    /// Перекладывает чужие кадры на видеокарте. Остаётся одна такая работа на каждый новый кадр.
    #[cfg(target_os = "android")]
    fn flush_external(&mut self) {
        let Some((device, queue)) = &self.gpu else {
            return;
        };
        self.importer.forget_gone();
        for (tile, frame) in self.pending_external.drain(..) {
            let Some(texture) = self.storage.get(tile.texture_id) else {
                continue;
            };
            let at = (tile.bounds.origin.x.0 as u32, tile.bounds.origin.y.0 as u32);
            if let Err(error) =
                self.importer.draw(device, queue, &frame, &texture.view, texture.format, at)
            {
                log::error!("буфер программы не принят, дальше кадры копирует процессор: {error:#}");
                crate::external::set_ready(false);
            }
        }
    }

    fn flush_uploads(&mut self) {
        let Some((_, queue)) = &self.gpu else {
            return;
        };
        for upload in self.pending_uploads.drain(..) {
            let Some(texture) = self.storage.get(upload.id) else {
                continue;
            };
            let bytes_per_pixel = texture.bytes_per_pixel();

            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: upload.bounds.origin.x.0 as u32,
                        y: upload.bounds.origin.y.0 as u32,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                &upload.data,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(upload.bounds.size.width.0 as u32 * bytes_per_pixel as u32),
                    rows_per_image: None,
                },
                wgpu::Extent3d {
                    width: upload.bounds.size.width.0 as u32,
                    height: upload.bounds.size.height.0 as u32,
                    depth_or_array_layers: 1,
                },
            );
        }
        // После загрузок: на том же месте могла лежать уже ненужная картинка.
        #[cfg(target_os = "android")]
        self.flush_external();
    }
}

#[derive(Default)]
struct WgpuAtlasStorage {
    monochrome_textures: AtlasTextureList<WgpuAtlasTexture>,
    subpixel_textures: AtlasTextureList<WgpuAtlasTexture>,
    polychrome_textures: AtlasTextureList<WgpuAtlasTexture>,
}

impl ops::Index<AtlasTextureKind> for WgpuAtlasStorage {
    type Output = AtlasTextureList<WgpuAtlasTexture>;
    fn index(&self, kind: AtlasTextureKind) -> &Self::Output {
        match kind {
            AtlasTextureKind::Monochrome => &self.monochrome_textures,
            AtlasTextureKind::Subpixel => &self.subpixel_textures,
            AtlasTextureKind::Polychrome => &self.polychrome_textures,
        }
    }
}

impl ops::IndexMut<AtlasTextureKind> for WgpuAtlasStorage {
    fn index_mut(&mut self, kind: AtlasTextureKind) -> &mut Self::Output {
        match kind {
            AtlasTextureKind::Monochrome => &mut self.monochrome_textures,
            AtlasTextureKind::Subpixel => &mut self.subpixel_textures,
            AtlasTextureKind::Polychrome => &mut self.polychrome_textures,
        }
    }
}

impl WgpuAtlasStorage {
    fn get(&self, id: AtlasTextureId) -> Option<&WgpuAtlasTexture> {
        self[id.kind]
            .textures
            .get(id.index as usize)
            .and_then(|t| t.as_ref())
    }
}

struct WgpuAtlasTexture {
    id: AtlasTextureId,
    generation: u64,
    allocator: BucketedAtlasAllocator,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    format: wgpu::TextureFormat,
    live_atlas_keys: u32,
}

impl WgpuAtlasTexture {
    fn allocate(&mut self, size: Size<DevicePixels>) -> Option<AtlasTile> {
        let allocation = self.allocator.allocate(device_size_to_etagere(size))?;
        let tile = AtlasTile {
            texture_id: self.id,
            tile_id: allocation.id.into(),
            padding: 0,
            bounds: Bounds {
                origin: etagere_point_to_device(allocation.rectangle.min),
                size,
            },
        };
        self.live_atlas_keys += 1;
        Some(tile)
    }

    fn is_drawable(&self) -> bool {
        self.texture.usage().contains(wgpu::TextureUsages::RENDER_ATTACHMENT)
    }

    fn bytes_per_pixel(&self) -> u8 {
        match self.format {
            wgpu::TextureFormat::R8Unorm => 1,
            wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm => 4,
            _ => 4,
        }
    }

    fn decrement_ref_count(&mut self) {
        self.live_atlas_keys -= 1;
    }

    fn is_unreferenced(&self) -> bool {
        self.live_atlas_keys == 0
    }
}

/// Reorders channels for the texture. Images also get their color multiplied by alpha:
/// linear filtering mixes channels separately, and transparent pixels would tint their neighbors.
fn upload_data(bytes: &[u8], format: wgpu::TextureFormat, kind: AtlasTextureKind) -> Vec<u8> {
    let swap = format == wgpu::TextureFormat::Rgba8Unorm;
    let multiply = kind == AtlasTextureKind::Polychrome;
    let mut data = bytes.to_vec();
    if !swap && !multiply {
        return data;
    }
    for pixel in data.chunks_exact_mut(4) {
        if swap {
            pixel.swap(0, 2);
        }
        let alpha = u16::from(pixel[3]);
        if multiply && alpha != 255 {
            for channel in &mut pixel[..3] {
                *channel = ((u16::from(*channel) * alpha + 127) / 255) as u8;
            }
        }
    }
    data
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use super::*;
    use gpui::block_on;
    use gpui::{ImageId, RenderImageParams};
    use std::sync::Arc;

    fn test_device_and_queue() -> anyhow::Result<(Arc<wgpu::Device>, Arc<wgpu::Queue>)> {
        block_on(async {
            let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
                backends: wgpu::Backends::all(),
                flags: wgpu::InstanceFlags::default(),
                backend_options: wgpu::BackendOptions::default(),
                memory_budget_thresholds: wgpu::MemoryBudgetThresholds::default(),
                display: None,
            });
            let adapter = instance
                .request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::LowPower,
                    compatible_surface: None,
                    force_fallback_adapter: false,
                    apply_limit_buckets: false,
                })
                .await
                .map_err(|error| anyhow::anyhow!("failed to request adapter: {error}"))?;
            let (device, queue) = adapter
                .request_device(&wgpu::DeviceDescriptor {
                    label: Some("wgpu_atlas_test_device"),
                    required_features: wgpu::Features::empty(),
                    required_limits: wgpu::Limits::downlevel_defaults()
                        .using_resolution(adapter.limits())
                        .using_alignment(adapter.limits()),
                    memory_hints: wgpu::MemoryHints::MemoryUsage,
                    trace: wgpu::Trace::Off,
                    experimental_features: wgpu::ExperimentalFeatures::disabled(),
                })
                .await
                .map_err(|error| anyhow::anyhow!("failed to request device: {error}"))?;
            Ok((Arc::new(device), Arc::new(queue)))
        })
    }

    #[test]
    fn before_frame_skips_uploads_for_removed_texture() -> anyhow::Result<()> {
        let (device, queue) = test_device_and_queue()?;

        let atlas = WgpuAtlas::new(device, queue, wgpu::TextureFormat::Bgra8Unorm);
        let key = AtlasKey::Image(RenderImageParams {
            image_id: ImageId(1),
            frame_index: 0,
        });
        let size = Size {
            width: DevicePixels(1),
            height: DevicePixels(1),
        };
        let mut build = || Ok(Some((size, Cow::Owned(vec![0, 0, 0, 255]))));

        // Regression test: before the fix, this panicked in flush_uploads
        atlas
            .get_or_insert_with(key.clone(), &mut build)?
            .expect("tile should be created");
        atlas.remove(&key);
        atlas.before_frame();
        Ok(())
    }

    #[test]
    fn released_atlas_keeps_no_device() -> anyhow::Result<()> {
        let (device, queue) = test_device_and_queue()?;
        let alive = Arc::downgrade(&device);
        let atlas = WgpuAtlas::new(device, queue, wgpu::TextureFormat::Bgra8Unorm);
        let key = AtlasKey::Image(RenderImageParams { image_id: ImageId(1), frame_index: 0 });
        let size = Size { width: DevicePixels(1), height: DevicePixels(1) };
        let mut build = || Ok(Some((size, Cow::Owned(vec![0, 0, 0, 255]))));
        let id = atlas.get_or_insert_with(key.clone(), &mut build)?.unwrap().texture_id;

        atlas.release();
        assert!(alive.upgrade().is_none(), "the device must be closed");
        assert!(atlas.get_texture_info(id).is_none());
        // What may still happen while the window is hidden.
        atlas.before_frame();
        atlas.remove(&key);
        assert!(atlas.get_or_insert_with(key.clone(), &mut build).is_err());

        let (device, queue) = test_device_and_queue()?;
        atlas.0.lock().backend.gpu = Some((device, queue));
        assert!(atlas.get_or_insert_with(key, &mut build)?.is_some());
        atlas.before_frame();
        Ok(())
    }

    #[test]
    fn remove_deallocates_tile_space_for_reuse() -> anyhow::Result<()> {
        let (device, queue) = test_device_and_queue()?;
        let atlas = WgpuAtlas::new(device, queue, wgpu::TextureFormat::Bgra8Unorm);

        let small = Size {
            width: DevicePixels(64),
            height: DevicePixels(64),
        };
        let big = Size {
            width: DevicePixels(700),
            height: DevicePixels(700),
        };

        let make_key = |image_id: usize| {
            AtlasKey::Image(RenderImageParams {
                image_id: ImageId(image_id),
                frame_index: 0,
            })
        };
        let insert = |key: AtlasKey, size: Size<DevicePixels>| {
            let byte_count = (size.width.0 as usize) * (size.height.0 as usize) * 4;
            atlas
                .get_or_insert_with(key, &mut || {
                    Ok(Some((size, Cow::Owned(vec![0u8; byte_count]))))
                })
                .expect("allocation should succeed")
                .expect("callback returns Some")
        };

        let keeper_key = make_key(1);
        let big_key_a = make_key(2);
        let big_key_b = make_key(3);

        let keeper_tile = insert(keeper_key, small);
        let tile_a = insert(big_key_a.clone(), big);
        assert_eq!(keeper_tile.texture_id, tile_a.texture_id);

        atlas.remove(&big_key_a);
        let tile_b = insert(big_key_b, big);
        assert_eq!(tile_b.texture_id, keeper_tile.texture_id);
        Ok(())
    }

    #[test]
    fn reused_texture_id_has_new_generation() -> anyhow::Result<()> {
        let (device, queue) = test_device_and_queue()?;
        let atlas = WgpuAtlas::new(device, queue, wgpu::TextureFormat::Bgra8Unorm);
        let size = Size {
            width: DevicePixels(700),
            height: DevicePixels(700),
        };
        let make_key = |image_id| {
            AtlasKey::Image(RenderImageParams {
                image_id: ImageId(image_id),
                frame_index: 0,
            })
        };
        let insert = |key: AtlasKey| {
            atlas
                .get_or_insert_with(key, &mut || {
                    Ok(Some((
                        size,
                        Cow::Owned(vec![0; size.width.0 as usize * size.height.0 as usize * 4]),
                    )))
                })
                .expect("allocation should succeed")
                .expect("callback returns Some")
        };

        let first_key = make_key(1);
        let first_tile = insert(first_key.clone());
        let first_generation = atlas
            .get_texture_info(first_tile.texture_id)
            .context("first texture should exist")?
            .generation;
        atlas.remove(&first_key);
        assert!(atlas.get_texture_info(first_tile.texture_id).is_none());

        let second_tile = insert(make_key(2));
        let second_generation = atlas
            .get_texture_info(second_tile.texture_id)
            .context("second texture should exist")?
            .generation;

        assert_eq!(second_tile.texture_id, first_tile.texture_id);
        assert_ne!(second_generation, first_generation);
        Ok(())
    }

    #[cfg(target_os = "android")]
    #[test]
    fn removed_external_frame_never_covers_another_image() -> anyhow::Result<()> {
        use crate::external::{ExternalFrame, forget, show};
        let (device, queue) = test_device_and_queue()?;
        let atlas = WgpuAtlas::new(device, queue, wgpu::TextureFormat::Bgra8Unorm);
        let key = |id| AtlasKey::Image(RenderImageParams { image_id: ImageId(id), frame_index: 0 });
        for (id, side) in [(901, 64), (902, 400)] {
            show(
                ImageId(id),
                ExternalFrame {
                    buffer: id as u64,
                    fd: std::fs::File::open("/dev/null")?.into(),
                    size: (400, 400),
                    stride: 1600,
                    offset: 0,
                    opaque: true,
                    crop: (0, 0, side, side),
                    hold: Arc::new(()),
                    gone: Arc::new(|| false),
                },
            );
        }
        let old = atlas.get_or_insert_with(key(901), &mut || Ok(None))?.expect("tile");
        atlas.get_or_insert_with(key(902), &mut || Ok(None))?.expect("tile");
        atlas.remove(&key(901));
        let size = Size { width: DevicePixels(64), height: DevicePixels(64) };
        let new = atlas
            .get_or_insert_with(key(903), &mut || Ok(Some((size, Cow::Owned(vec![1; 64 * 64 * 4])))))?
            .expect("tile");
        assert_eq!((new.texture_id, new.bounds), (old.texture_id, old.bounds));
        let waiting = atlas.0.lock().backend.pending_external.len();
        forget(ImageId(901));
        forget(ImageId(902));
        assert_eq!(waiting, 1, "only the frame that is still shown");
        Ok(())
    }

    #[test]
    fn upload_data_preserves_subpixel_glyphs() {
        let input = vec![0x10, 0x20, 0x30, 0x40];
        assert_eq!(
            upload_data(&input, wgpu::TextureFormat::Bgra8Unorm, AtlasTextureKind::Subpixel),
            input
        );
    }

    #[test]
    fn upload_data_multiplies_images_by_alpha() {
        let input = vec![10, 20, 30, 255, 200, 100, 1, 128, 255, 255, 255, 0];
        assert_eq!(
            upload_data(&input, wgpu::TextureFormat::Bgra8Unorm, AtlasTextureKind::Polychrome),
            vec![10, 20, 30, 255, 100, 50, 1, 128, 0, 0, 0, 0]
        );
        assert_eq!(
            upload_data(&input, wgpu::TextureFormat::Rgba8Unorm, AtlasTextureKind::Polychrome),
            vec![30, 20, 10, 255, 1, 50, 100, 128, 0, 0, 0, 0]
        );
    }

    #[test]
    fn upload_data_converts_bgra_to_rgba() {
        let input = vec![0x10, 0x20, 0x30, 0x40, 0xAA, 0xBB, 0xCC, 0xDD];
        assert_eq!(
            upload_data(&input, wgpu::TextureFormat::Rgba8Unorm, AtlasTextureKind::Subpixel),
            vec![0x30, 0x20, 0x10, 0x40, 0xCC, 0xBB, 0xAA, 0xDD]
        );
    }
}
