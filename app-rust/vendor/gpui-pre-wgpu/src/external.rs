//! Картинки, которые другая программа нарисовала в своей видеопамяти (dmabuf).
//!
//! Видеокарта перекладывает их в текстуру интерфейса сама, процессор пиксели не трогает.
use gpui::ImageId;
use parking_lot::Mutex;
use std::{
    any::Any,
    os::fd::OwnedFd,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Sender, channel},
    },
    thread,
    time::Duration,
};

/// Нужна устройству, чтобы принимать чужие буферы.
pub const FEATURE: wgpu::Features = wgpu::Features::VULKAN_EXTERNAL_MEMORY_DMA_BUF;

/// Устройство открыто с [`FEATURE`], и ни один буфер ещё не отвергнут.
static READY: AtomicBool = AtomicBool::new(false);
/// Кадры, которые надо показать вместо картинок с этими номерами.
static SHOWN: Mutex<Vec<(ImageId, Arc<ExternalFrame>)>> = Mutex::new(Vec::new());

/// Можно ли отдавать кадры видеокарте.
pub fn ready() -> bool {
    READY.load(Ordering::Relaxed)
}

pub(crate) fn set_ready(ready: bool) {
    READY.store(ready, Ordering::Relaxed);
}

/// Показывает кадр вместо картинки `image`, пока её не уберёт [`forget`].
pub fn show(image: ImageId, frame: ExternalFrame) {
    SHOWN.lock().push((image, Arc::new(frame)));
}

/// Возвращает буфер программе, как только его дочитает видеокарта.
pub fn forget(image: ImageId) {
    // Буфер отпускается уже без замка.
    let frame = {
        let mut shown = SHOWN.lock();
        shown.iter().position(|(id, _)| *id == image).map(|i| shown.swap_remove(i))
    };
    drop(frame);
}

pub(crate) fn find(image: ImageId) -> Option<Arc<ExternalFrame>> {
    SHOWN.lock().iter().find(|(id, _)| *id == image).map(|(_, frame)| frame.clone())
}

/// Столько импортированных буферов помнится сразу. У окна их обычно три или четыре.
const REMEMBERED: usize = 16;

/// Кадр в чужом линейном буфере, 4 байта на точку: B, G, R, A.
pub struct ExternalFrame {
    /// Номер буфера. Один и тот же номер всегда означает одну и ту же память.
    pub buffer: u64,
    pub fd: OwnedFd,
    pub size: (u32, u32),
    pub stride: u32,
    pub offset: u32,
    /// Четвёртый байт не прозрачность, а мусор.
    pub opaque: bool,
    /// Видимая часть: x, y, ширина, высота.
    pub crop: (u32, u32, u32, u32),
    /// Освобождается, когда видеокарта дочитала буфер.
    pub hold: Hold,
    /// Программа удалила буфер, и память под него больше не нужна.
    pub gone: Gone,
}

type Hold = Arc<dyn Any + Send + Sync>;
type Gone = Arc<dyn Fn() -> bool + Send + Sync>;

/// Буфер, уже знакомый видеокарте.
struct Known {
    number: u64,
    group: wgpu::BindGroup,
    part: wgpu::Buffer,
    gone: Gone,
}

/// Размер `Part` в байтах.
const PART: usize = 32;

const SHADER: &str = "
@group(0) @binding(0) var image: texture_2d<f32>;
struct Part { origin: vec2<f32>, target_origin: vec2<f32>, opaque: f32 }
@group(0) @binding(1) var<uniform> part: Part;
@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(f32(i & 1u) * 4.0 - 1.0, f32(i >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}
@fragment fn fs(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let c = textureLoad(image, vec2<i32>(at.xy - part.target_origin + part.origin), 0);
    if (part.opaque > 0.5 || c.a >= 1.0) { return vec4<f32>(c.rgb, 1.0); }
    if (c.a <= 0.0) { return vec4<f32>(0.0); }
    return vec4<f32>(min(c.rgb / c.a, vec3<f32>(1.0)), c.a);
}";

/// Рисует чужие кадры в свою текстуру.
#[derive(Default)]
pub struct Importer {
    pipeline: Option<(wgpu::TextureFormat, wgpu::RenderPipeline)>,
    buffers: Vec<Known>,
    /// Кадры, которые видеокарта ещё читает.
    reading: Option<Sender<(wgpu::SubmissionIndex, Hold)>>,
}

impl Importer {
    /// Отпускает память буферов, которых у программ уже нет.
    pub fn forget_gone(&mut self) {
        self.buffers.retain(|known| !(known.gone)());
    }

    /// Рисует кадр в `target`, начиная с точки `at`. Работа уходит в очередь сразу.
    pub fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: &ExternalFrame,
        target: &wgpu::TextureView,
        format: wgpu::TextureFormat,
        at: (u32, u32),
    ) -> anyhow::Result<()> {
        if self.pipeline.as_ref().is_none_or(|(f, _)| *f != format) {
            self.pipeline = Some((format, pipeline(device, format)));
            self.buffers.clear();
        }
        let Some((_, pipeline)) = &self.pipeline else { unreachable!() };
        // Последний использованный стоит в конце, лишним становится самый старый.
        let known = match self.buffers.iter().position(|known| known.number == frame.buffer) {
            Some(i) => self.buffers.remove(i),
            None => {
                let view = import(device, frame)?.create_view(&Default::default());
                let part = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("external"),
                    size: PART as u64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("external"),
                    layout: &pipeline.get_bind_group_layout(0),
                    entries: &[
                        wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) },
                        wgpu::BindGroupEntry { binding: 1, resource: part.as_entire_binding() },
                    ],
                });
                Known { number: frame.buffer, group, part, gone: frame.gone.clone() }
            }
        };
        if self.buffers.len() >= REMEMBERED {
            self.buffers.remove(0);
        }
        self.buffers.push(known);
        let Known { group, part, .. } = &self.buffers[self.buffers.len() - 1];

        let (x, y, w, h) = frame.crop;
        let opaque = f32::from(u8::from(frame.opaque));
        let numbers = [x as f32, y as f32, at.0 as f32, at.1 as f32, opaque, 0.0, 0.0, 0.0];
        queue.write_buffer(part, 0, bytemuck::cast_slice(&numbers));
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("external"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    resolve_target: None,
                    // В той же текстуре могут лежать другие картинки.
                    ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
                    depth_slice: None,
                })],
                ..Default::default()
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, group, &[]);
            pass.set_scissor_rect(at.0, at.1, w, h);
            pass.draw(0..3, 0..1);
        }
        let index = queue.submit([encoder.finish()]);
        // Если поток уже завершился, буфер освобождается здесь.
        let _ = self.reading.get_or_insert_with(|| release_when_read(device)).send((index, frame.hold.clone()));
        Ok(())
    }
}

/// Возвращает буферы, как только видеокарта их дочитала. Ждать следующего кадра окна нельзя:
/// программа без свободного буфера его не нарисует.
fn release_when_read(device: &wgpu::Device) -> Sender<(wgpu::SubmissionIndex, Hold)> {
    let (sender, frames) = channel();
    let device = device.clone();
    thread::spawn(move || {
        for (index, hold) in frames {
            let wait = wgpu::PollType::Wait { submission_index: Some(index), timeout: Some(Duration::from_secs(1)) };
            if let Err(error) = device.poll(wait) {
                log::warn!("видеокарта не ответила, читая кадр программы: {error}");
            }
            drop(hold);
        }
    });
    sender
}

fn pipeline(device: &wgpu::Device, format: wgpu::TextureFormat) -> wgpu::RenderPipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("external"),
        source: wgpu::ShaderSource::Wgsl(SHADER.into()),
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("external"),
        layout: None,
        vertex: wgpu::VertexState { module: &module, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[] },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs"),
            compilation_options: Default::default(),
            targets: &[Some(format.into())],
        }),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    })
}

fn import(device: &wgpu::Device, frame: &ExternalFrame) -> anyhow::Result<wgpu::Texture> {
    use wgpu::hal::{MemoryFlags, TextureDescriptor, api::Vulkan};
    let (width, height) = frame.size;
    let size = wgpu::Extent3d { width, height, depth_or_array_layers: 1 };
    let (mip_level_count, sample_count, dimension) = (1, 1, wgpu::TextureDimension::D2);
    let format = wgpu::TextureFormat::Bgra8Unorm;
    let fd = frame.fd.try_clone()?;
    // SAFETY: буфер линейный, его размеры проверил композитор; `hold` не даёт его освободить до конца чтения.
    unsafe {
        let texture = device
            .as_hal::<Vulkan>()
            .ok_or_else(|| anyhow::anyhow!("не Vulkan"))?
            .texture_from_dmabuf_fd(
                fd,
                &TextureDescriptor {
                    label: Some("external"),
                    size,
                    mip_level_count,
                    sample_count,
                    dimension,
                    format,
                    usage: wgpu::TextureUses::RESOURCE,
                    memory_flags: MemoryFlags::empty(),
                    view_formats: vec![],
                },
                0,
                frame.stride.into(),
                frame.offset.into(),
            )?;
        Ok(device.create_texture_from_hal::<Vulkan>(
            texture,
            &wgpu::TextureDescriptor {
                label: Some("external"),
                size,
                mip_level_count,
                sample_count,
                dimension,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
            // Без этого первый переход разрешил бы драйверу стереть содержимое.
            wgpu::TextureUses::RESOURCE,
        ))
    }
}
