use std::time::Instant;
use wgpu::util::DeviceExt;

const W: u32 = 960;
const H: u32 = 640;
const N: usize = 80 * 40;
fn main() {
    pollster::block_on(run());
}
async fn run() {
    let ins = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN,
        flags: wgpu::InstanceFlags::default().with_env(),
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let ad = ins
        .request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: None,
            force_fallback_adapter: false,
            ..Default::default()
        })
        .await
        .expect("Vulkan adapter");
    println!("adapter={:?}", ad.get_info());
    let (dev, q) = ad
        .request_device(&wgpu::DeviceDescriptor {
            label: None,
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(),
            memory_hints: Default::default(),
            ..Default::default()
        })
        .await
        .unwrap();
    let tex = dev.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: W,
            height: H,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        view_formats: &[],
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    });
    let buf = dev.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: (W * H * 4) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let shader = dev.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(
            r#"
            struct Out { @builtin(position) pos: vec4f, @location(0) color: vec4f }
            @vertex fn vs(@location(0) pos: vec2f, @location(1) color: vec4f) -> Out {
                return Out(vec4f(pos, 0.0, 1.0), color);
            }
            @fragment fn fs(v: Out) -> @location(0) vec4f { return v.color; }
        "#
            .into(),
        ),
    });
    let pl = dev.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: None,
        layout: None,
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs"),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: 24,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![0=>Float32x2,1=>Float32x4],
            })],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs"),
            targets: &[Some(wgpu::ColorTargetState {
                format: wgpu::TextureFormat::Rgba8Unorm,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: Default::default(),
        }),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    });
    let stride = ((W * 4 + 255) / 256) * 256;
    let mut times = Vec::new();

    for frame in 0..150 {
        let t = Instant::now();
        let mut v = Vec::with_capacity(N * 6 * 6);
        for y in 0..40 {
            for x in 0..80 {
                let x0 = x as f32 / 40. - 1.;
                let x1 = (x + 1) as f32 / 40. - 1.;
                let y0 = 1. - y as f32 / 20.;
                let y1 = 1. - (y + 1) as f32 / 20.;
                let c = if ((x + y * 80 + frame) % 2) == 0 {
                    [0.2, 0.4, 0.6, 1.]
                } else {
                    [0.8, 0.6, 0.2, 1.]
                };
                for (px, py) in [(x0, y0), (x1, y0), (x1, y1), (x0, y0), (x1, y1), (x0, y1)] {
                    v.extend_from_slice(&[px, py, c[0], c[1], c[2], c[3]]);
                }
            }
        }
        let vb = dev.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: bytemuck::cast_slice(&v),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let mut e = dev.create_command_encoder(&Default::default());
        {
            let mut p = e.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &tex.create_view(&Default::default()),
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                occlusion_query_set: None,
                timestamp_writes: None,
                multiview_mask: None,
            });
            p.set_pipeline(&pl);
            p.set_vertex_buffer(0, vb.slice(..));
            p.draw(0..(N * 6) as u32, 0..1)
        }
        e.copy_texture_to_buffer(
            tex.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buf,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(stride),
                    rows_per_image: Some(H),
                },
            },
            wgpu::Extent3d {
                width: W,
                height: H,
                depth_or_array_layers: 1,
            },
        );
        q.submit(Some(e.finish()));
        let s = buf.slice(..);
        s.map_async(wgpu::MapMode::Read, |result| result.expect("readback"));
        dev.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let image = s.get_mapped_range().unwrap().to_vec();
        buf.unmap();
        let elapsed = t.elapsed().as_secs_f64() * 1000.;
        for i in 0..N {
            let offset = ((i / 80 * 16 + 8) * W as usize + i % 80 * 12 + 6) * 4;
            let expected = if (i + frame) % 2 == 0 {
                [51, 102, 153, 255]
            } else {
                [204, 153, 51, 255]
            };
            assert!(
                image[offset..offset + 4]
                    .iter()
                    .zip(expected)
                    .all(|(a, b)| a.abs_diff(b) <= 3),
                "frame {frame} cell {i}"
            );
        }
        if frame >= 30 {
            times.push(elapsed);
        }
    }
    times.sort_by(f64::total_cmp);
    println!(
        "wgpu frames=120 median_ms={:.3} p95_ms={:.3}",
        (times[59] + times[60]) / 2.,
        times[113]
    );
}
