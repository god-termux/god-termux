//! Команда `god_bench` для Bash из Arch: проверяет картинку и меряет скорость видеокарты.
//!
//! Её вызывает `garch gpu bench`, он же `gpubench`. Каждая строка ответа — ключ и числа, `step`
//! называет начатую проверку: по нему видно, где драйвер упал или завис. Лежит внутри `swapchain`,
//! потому что пользуется его структурами Vulkan и Wayland, а окно выводит тем же путём, что и программы.
//!
//! Шейдеры собираются в `shaders`: `glslangValidator -V --target-env vulkan1.1 -g0 -o X.spv X`.
use super::*;
use crate::probe::{Builtin, Doc};
use crate::{vk_icdGetInstanceProcAddr, AppInfo, InstanceInfo};
use core::fmt::Write;

static DOC: Doc = Doc([c"Check and measure the GPU through the Vulkan driver.".as_ptr(), ptr::null()]);

/// Изменяемая, потому что Bash пишет в неё свои пометки при загрузке.
#[unsafe(no_mangle)]
static mut god_bench_struct: Builtin = Builtin::new(c"god_bench", run, &DOC);

unsafe extern "C" fn run(_: *const c_void) -> c_int {
    // SAFETY: структуры ниже повторяют vulkan_core.h, все указатели живут до конца вызовов.
    match unsafe { bench() } {
        Ok(()) => 0,
        Err(Failure(what, code)) => {
            say(format_args!("error {what} {code}"));
            1
        }
    }
}

struct Failure(&'static str, Status);
type Outcome<T = ()> = Result<T, Failure>;

fn check(what: &'static str, code: Status) -> Outcome {
    if code == SUCCESS { Ok(()) } else { Err(Failure(what, code)) }
}

struct Out;
impl Write for Out {
    fn write_str(&mut self, text: &str) -> core::fmt::Result {
        // SAFETY: строка живёт до конца вызова.
        unsafe { crate::probe::write(1, text.as_ptr().cast(), text.len()) };
        Ok(())
    }
}
fn say(line: core::fmt::Arguments) {
    let _ = writeln!(Out, "{line}");
}

macro_rules! structures {
    ($($name:ident { $($field:ident: $type:ty),* $(,)? })*) => {
        $(#[repr(C)]
        #[derive(Clone, Copy)]
        struct $name { kind: u32, next: *const c_void, $($field: $type),* })*
    };
}
type Any = *const c_void;
structures! {
    QueueInfo { flags: u32, family: u32, count: u32, priorities: *const f32 }
    Rendering13 { on: u32 }
    PoolInfo { flags: u32, family: u32 }
    CommandsInfo { pool: Handle, level: u32, count: u32 }
    BeginInfo { flags: u32, inherit: Any }
    ViewInfo { flags: u32, image: Handle, view: u32, format: u32, swizzle: [u32; 4], range: [u32; 5] }
    BufferInfo { flags: u32, size: u64, usage: u32, sharing: u32, family_count: u32, families: Any }
    ModuleInfo { flags: u32, size: usize, code: Any }
    PipelineLayoutInfo { flags: u32, set_count: u32, sets: Any, push_count: u32, push: *const [u32; 3] }
    Stage { flags: u32, stage: u32, module: Handle, entry: *const c_char, constants: Any }
    VertexInput { flags: u32, binding_count: u32, bindings: Any, attribute_count: u32, attributes: Any }
    Assembly { flags: u32, topology: u32, restart: u32 }
    Viewports { flags: u32, viewport_count: u32, viewports: Any, scissor_count: u32, scissors: Any }
    Raster { flags: u32, clamp: u32, discard: u32, polygon: u32, cull: u32, front: u32, bias: u32, biases: [f32; 3], line: f32 }
    Multisample { flags: u32, samples: u32, shading: u32, least: f32, mask: Any, to_coverage: u32, to_one: u32 }
    Blend { flags: u32, logic: u32, operation: u32, count: u32, targets: *const [u32; 8], constants: [f32; 4] }
    Dynamic { flags: u32, count: u32, states: *const u32 }
    PipelineFormats { mask: u32, count: u32, formats: *const u32, depth: u32, stencil: u32 }
    PipelineInfo {
        flags: u32, stage_count: u32, stages: *const Stage, vertex: *const VertexInput, assembly: *const Assembly,
        tessellation: Any, viewports: *const Viewports, raster: *const Raster, multisample: *const Multisample,
        depth: Any, blend: *const Blend, dynamic: *const Dynamic, layout: Handle, pass: Handle, subpass: u32,
        base: Handle, base_index: i32,
    }
    Attachment {
        view: Handle, layout: u32, resolve: u32, resolve_view: Handle, resolve_layout: u32, load: u32, store: u32, clear: [f32; 4],
    }
    RenderInfo {
        flags: u32, offset: [i32; 2], size: [u32; 2], layers: u32, mask: u32, count: u32, colors: *const Attachment, depth: Any, stencil: Any,
    }
    Barrier { from: u32, to: u32, old: u32, new: u32, families: [u32; 2], image: Handle, range: [u32; 5] }
    SemaphoreInfo { flags: u32 }
    WaylandInfo { flags: u32, display: Object, surface: Object }
}

#[repr(C)]
struct Copy {
    offset: u64,
    row: [u32; 2],
    layers: [u32; 4],
    start: [i32; 3],
    size: [u32; 3],
}

macro_rules! functions {
    ($($name:ident = $vulkan:literal: fn($($arg:ty),*);)*) => {
        /// Функции без ответа тоже объявлены со `Status`: его просто не читают.
        struct Functions { $($name: unsafe extern "C" fn($($arg),*) -> Status),* }
        impl Functions {
            unsafe fn load(device: Object, find: Lookup) -> Outcome<Self> {
                // SAFETY: подписи взяты из vulkan_core.h, имена оканчиваются нулём.
                unsafe {
                    Ok(Self { $($name: match find(device, concat!($vulkan, "\0").as_ptr().cast()) {
                        Some(found) => mem::transmute::<Function, unsafe extern "C" fn($($arg),*) -> Status>(found),
                        None => return Err(Failure($vulkan, 0)),
                    }),* })
                }
            }
        }
    };
}
functions! {
    get_queue = "vkGetDeviceQueue": fn(Object, u32, u32, *mut Object);
    create_pool = "vkCreateCommandPool": fn(Object, *const PoolInfo, Any, *mut Handle);
    allocate_commands = "vkAllocateCommandBuffers": fn(Object, *const CommandsInfo, *mut Object);
    begin = "vkBeginCommandBuffer": fn(Object, *const BeginInfo);
    end = "vkEndCommandBuffer": fn(Object);
    barrier = "vkCmdPipelineBarrier": fn(Object, u32, u32, u32, u32, Any, u32, Any, u32, *const Barrier);
    begin_rendering = "vkCmdBeginRendering": fn(Object, *const RenderInfo);
    end_rendering = "vkCmdEndRendering": fn(Object);
    bind_pipeline = "vkCmdBindPipeline": fn(Object, u32, Handle);
    viewport = "vkCmdSetViewport": fn(Object, u32, u32, *const [f32; 6]);
    scissor = "vkCmdSetScissor": fn(Object, u32, u32, *const [u32; 4]);
    push = "vkCmdPushConstants": fn(Object, Handle, u32, u32, u32, *const f32);
    draw = "vkCmdDraw": fn(Object, u32, u32, u32, u32);
    copy = "vkCmdCopyImageToBuffer": fn(Object, Handle, u32, Handle, u32, *const Copy);
    create_image = "vkCreateImage": fn(Object, *const ImageInfo, Any, *mut Handle);
    image_needs = "vkGetImageMemoryRequirements": fn(Object, Handle, *mut Requirements);
    bind_image = "vkBindImageMemory": fn(Object, Handle, Handle, u64);
    create_view = "vkCreateImageView": fn(Object, *const ViewInfo, Any, *mut Handle);
    create_buffer = "vkCreateBuffer": fn(Object, *const BufferInfo, Any, *mut Handle);
    buffer_needs = "vkGetBufferMemoryRequirements": fn(Object, Handle, *mut Requirements);
    bind_buffer = "vkBindBufferMemory": fn(Object, Handle, Handle, u64);
    allocate = "vkAllocateMemory": fn(Object, *const MemoryInfo, Any, *mut Handle);
    map = "vkMapMemory": fn(Object, Handle, u64, u64, u32, *mut *mut u8);
    create_module = "vkCreateShaderModule": fn(Object, *const ModuleInfo, Any, *mut Handle);
    create_layout = "vkCreatePipelineLayout": fn(Object, *const PipelineLayoutInfo, Any, *mut Handle);
    create_pipelines = "vkCreateGraphicsPipelines": fn(Object, Handle, u32, *const PipelineInfo, Any, *mut Handle);
    create_fence = "vkCreateFence": fn(Object, *const FenceInfo, Any, *mut Handle);
    create_semaphore = "vkCreateSemaphore": fn(Object, *const SemaphoreInfo, Any, *mut Handle);
    wait_fences = "vkWaitForFences": fn(Object, u32, *const Handle, u32, u64);
    reset_fences = "vkResetFences": fn(Object, u32, *const Handle);
    submit = "vkQueueSubmit": fn(Object, u32, *const SubmitInfo, Handle);
    idle = "vkDeviceWaitIdle": fn(Object);
    create_swapchain = "vkCreateSwapchainKHR": fn(Object, *const SwapchainInfo, Any, *mut Handle);
    images = "vkGetSwapchainImagesKHR": fn(Object, Handle, *mut u32, *mut Handle);
    acquire = "vkAcquireNextImageKHR": fn(Object, Handle, u64, Handle, Handle, *mut u32);
    present = "vkQueuePresentKHR": fn(Object, *const PresentInfo);
}

/// SPIR-V состоит из чисел по четыре байта, и лежать должен ровно.
#[repr(C, align(4))]
struct Code<T: ?Sized>(T);
macro_rules! shader {
    ($name:literal) => {{
        static CODE: &Code<[u8]> = &Code(*include_bytes!(concat!("shaders/", $name, ".spv")));
        &CODE.0
    }};
}

const RGBA8: u32 = 37;
const BGRA8: u32 = FORMATS[0];
const SIZE: [u32; 2] = [1080, 1920];
const COLOR: [u32; 5] = [1, 0, 1, 0, 1];
const LAYOUT_COLOR: u32 = 2;
const LAYOUT_COPY: u32 = 6;
const LAYOUT_PRESENT: u32 = 1_000_001_002;
const SECOND: u64 = 1_000_000_000;
/// Дольше одно задание не считается даже на самой слабой видеокарте.
const HANG: u64 = 8 * SECOND;

const FILL_LAYERS: u32 = 40;
const WORK_OPERATIONS: u64 = 128 * 4 * 8;
const TRIANGLES: u32 = 200_000;

#[derive(Clone, Copy)]
struct Target {
    image: Handle,
    view: Handle,
    size: [u32; 2],
}

/// Что нарисовать: конвейер, число вершин и слоёв.
#[derive(Clone, Copy)]
struct Drawing {
    pipeline: Handle,
    vertices: u32,
    layers: u32,
}

struct Gpu {
    f: Functions,
    device: Object,
    queue: Object,
    commands: Object,
    fence: Handle,
    layout: Handle,
    /// Число видов памяти и по два числа на каждый: свойства и куча.
    memory: [u32; 130],
}

unsafe fn bench() -> Outcome {
    // SAFETY: подписи и структуры взяты из vulkan_core.h.
    unsafe {
        say(format_args!("step start"));
        let find: Lookup = vk_icdGetInstanceProcAddr;
        const VULKAN_1_3: u32 = 1 << 22 | 3 << 12;
        let app = crate::probe::Application {
            app: AppInfo { kind: 0, next: ptr::null(), name: ptr::null(), version: 0, engine: ptr::null() },
            versions: [0, VULKAN_1_3],
        };
        let names = [c"VK_KHR_surface".as_ptr(), c"VK_KHR_wayland_surface".as_ptr()];
        let info = crate::probe::Instance {
            info: InstanceInfo { kind: 1, next: ptr::null(), flags: 0, app: &app.app },
            lists: [0, 0, names.len(), names.as_ptr() as usize],
        };
        macro_rules! instance_function {
            ($instance:expr, $name:literal, $type:ty) => {{
                let found = find($instance, concat!($name, "\0").as_ptr().cast()).ok_or(Failure($name, 0))?;
                mem::transmute::<Function, $type>(found)
            }};
        }
        let create = instance_function!(ptr::null_mut(), "vkCreateInstance", crate::CreateInstance);
        let mut instance = ptr::null_mut();
        check("vkCreateInstance", create(&info.info, ptr::null(), &mut instance))?;
        type Enumerate = unsafe extern "C" fn(Object, *mut u32, *mut Object) -> Status;
        let enumerate = instance_function!(instance, "vkEnumeratePhysicalDevices", Enumerate);
        let (mut physical, mut count) = (ptr::null_mut(), 1);
        if enumerate(instance, &mut count, &mut physical) < 0 || count == 0 {
            return Err(Failure("vkEnumeratePhysicalDevices", 0));
        }
        type Ask<T> = unsafe extern "C" fn(Object, *mut T);
        let mut about = [0u64; 128];
        instance_function!(instance, "vkGetPhysicalDeviceProperties", Ask<u64>)(physical, about.as_mut_ptr());
        let version = about[0] as u32;
        let name = CStr::from_ptr(about.as_ptr().cast::<c_char>().add(20));
        say(format_args!("gpu {}", name.to_str().unwrap_or("?")));
        say(format_args!("vulkan {}.{}", version >> 22 & 127, version >> 12 & 1023));
        if version < VULKAN_1_3 {
            return Err(Failure("Vulkan1.3", 0));
        }
        let mut memory = Code([0u32; 130]);
        instance_function!(instance, "vkGetPhysicalDeviceMemoryProperties", Ask<u32>)(physical, memory.0.as_mut_ptr());

        let priority = 1.0;
        let queue = QueueInfo { kind: 2, next: ptr::null(), flags: 0, family: 0, count: 1, priorities: &priority };
        let rendering = Rendering13 { kind: 1_000_044_003, next: ptr::null(), on: 1 };
        let extension = c"VK_KHR_swapchain".as_ptr();
        let info = DeviceInfo {
            kind: 3,
            next: (&raw const rendering).cast(),
            flags: 0,
            queue_count: 1,
            queues: (&raw const queue).cast(),
            layer_count: 0,
            layers: ptr::null(),
            extension_count: 1,
            extensions: &extension,
            features: ptr::null(),
        };
        // Сначала это: по нему прокладка находит функции драйвера, когда создаёт устройство.
        let find_device = instance_function!(instance, "vkGetDeviceProcAddr", Lookup);
        let create = instance_function!(instance, "vkCreateDevice", CreateDevice);
        let mut device = ptr::null_mut();
        check("vkCreateDevice", create(physical, &info, ptr::null(), &mut device))?;
        let gpu = Gpu::new(device, find_device, memory.0)?;

        let full = shader!("full.vert");
        say(format_args!("step picture"));
        let pattern = Drawing { pipeline: gpu.pipeline(full, shader!("check.frag"), RGBA8, false)?, vertices: 3, layers: 1 };
        // В таком порядке строк программы рисуют для себя, а в построчном отдают кадры окну.
        for (linear, name) in [(false, "picture"), (true, "frame")] {
            let wrong = gpu.compare(pattern, linear)?;
            say(format_args!("{name} {wrong}"));
        }

        let target = gpu.target(SIZE, false)?;
        let points = u64::from(SIZE[0] * SIZE[1]);
        say(format_args!("step fill"));
        let fill = Drawing { pipeline: gpu.pipeline(full, shader!("flat.frag"), RGBA8, true)?, vertices: 3, layers: FILL_LAYERS };
        // Миллионы точек в секунду.
        say(format_args!("fill {}", points * u64::from(FILL_LAYERS) * 1000 / gpu.measure(fill, target)?));
        say(format_args!("step work"));
        let work = Drawing { pipeline: gpu.pipeline(full, shader!("work.frag"), RGBA8, false)?, vertices: 3, layers: 1 };
        // Миллиарды операций в секунду.
        say(format_args!("work {}", points * WORK_OPERATIONS / gpu.measure(work, target)?));
        say(format_args!("step triangles"));
        let small = Drawing {
            pipeline: gpu.pipeline(shader!("small.vert"), shader!("flat.frag"), RGBA8, false)?,
            vertices: TRIANGLES * 3,
            layers: 1,
        };
        // Миллионы треугольников в секунду.
        say(format_args!("triangles {}", u64::from(TRIANGLES) * 1000 / gpu.measure(small, target)?));

        if !getenv(c"WAYLAND_DISPLAY".as_ptr()).is_null() {
            say(format_args!("step window"));
            if let Some(window) = Window::open() {
                type CreateSurface = unsafe extern "C" fn(Object, *const WaylandInfo, Any, *mut *const Surface) -> Status;
                let create = instance_function!(instance, "vkCreateWaylandSurfaceKHR", CreateSurface);
                let info = WaylandInfo { kind: 1_000_006_000, next: ptr::null(), flags: 0, display: window.display, surface: window.surface };
                let mut surface = ptr::null();
                check("vkCreateWaylandSurfaceKHR", create(instance, &info, ptr::null(), &mut surface))?;
                gpu.show(window, surface)?;
            }
        }
        say(format_args!("step end"));
        Ok(())
    }
}

impl Gpu {
    unsafe fn new(device: Object, find: Lookup, memory: [u32; 130]) -> Outcome<Self> {
        // SAFETY: см. `bench`.
        unsafe {
            let f = Functions::load(device, find)?;
            let (mut queue, mut commands) = (ptr::null_mut(), ptr::null_mut());
            let (mut pool, mut fence, mut layout) = (0, 0, 0);
            (f.get_queue)(device, 0, 0, &mut queue);
            const RESET: u32 = 2;
            let info = PoolInfo { kind: 39, next: ptr::null(), flags: RESET, family: 0 };
            check("vkCreateCommandPool", (f.create_pool)(device, &info, ptr::null(), &mut pool))?;
            let info = CommandsInfo { kind: 40, next: ptr::null(), pool, level: 0, count: 1 };
            check("vkAllocateCommandBuffers", (f.allocate_commands)(device, &info, &mut commands))?;
            let info = FenceInfo { kind: KIND_FENCE, next: ptr::null(), flags: 0 };
            check("vkCreateFence", (f.create_fence)(device, &info, ptr::null(), &mut fence))?;
            let push = [1, 0, 4];
            let info = PipelineLayoutInfo { kind: 30, next: ptr::null(), flags: 0, set_count: 0, sets: ptr::null(), push_count: 1, push: &push };
            check("vkCreatePipelineLayout", (f.create_layout)(device, &info, ptr::null(), &mut layout))?;
            Ok(Self { f, device, queue, commands, fence, layout, memory })
        }
    }

    /// Выделяет память одного из видов `types`, у которого есть свойства `wanted`.
    unsafe fn allocate(&self, needs: &Requirements, wanted: u32) -> Outcome<Handle> {
        let index = (0..self.memory[0].min(32))
            .find(|&i| needs.types >> i & 1 == 1 && self.memory[1 + 2 * i as usize] & wanted == wanted)
            .ok_or(Failure("memory type", 0))?;
        let info = MemoryInfo { kind: KIND_MEMORY, next: ptr::null(), size: needs.size, index };
        let mut memory = 0;
        // SAFETY: см. `bench`.
        check("vkAllocateMemory", unsafe { (self.f.allocate)(self.device, &info, ptr::null(), &mut memory) })?;
        Ok(memory)
    }

    unsafe fn view(&self, image: Handle, format: u32) -> Outcome<Handle> {
        let info = ViewInfo { kind: 15, next: ptr::null(), flags: 0, image, view: 1, format, swizzle: [0; 4], range: COLOR };
        let mut view = 0;
        // SAFETY: см. `bench`.
        check("vkCreateImageView", unsafe { (self.f.create_view)(self.device, &info, ptr::null(), &mut view) })?;
        Ok(view)
    }

    unsafe fn target(&self, size: [u32; 2], linear: bool) -> Outcome<Target> {
        const DRAW_AND_COPY: u32 = 0x10 | 1;
        let info = ImageInfo {
            kind: KIND_IMAGE,
            next: ptr::null(),
            flags: 0,
            image_type: 1,
            format: RGBA8,
            size: [size[0], size[1], 1],
            mips: 1,
            layers: 1,
            samples: 1,
            tiling: u32::from(linear),
            usage: DRAW_AND_COPY,
            sharing: 0,
            family_count: 0,
            families: ptr::null(),
            layout: 0,
        };
        // SAFETY: см. `bench`.
        unsafe {
            let mut image = 0;
            check("vkCreateImage", (self.f.create_image)(self.device, &info, ptr::null(), &mut image))?;
            let mut needs = Requirements::default();
            (self.f.image_needs)(self.device, image, &mut needs);
            let memory = self.allocate(&needs, 0)?;
            check("vkBindImageMemory", (self.f.bind_image)(self.device, image, memory, 0))?;
            Ok(Target { image, view: self.view(image, RGBA8)?, size })
        }
    }

    unsafe fn pipeline(&self, vertex: &[u8], fragment: &[u8], format: u32, blend: bool) -> Outcome<Handle> {
        // SAFETY: см. `bench`.
        unsafe {
            let module = |code: &[u8]| {
                let info = ModuleInfo { kind: 16, next: ptr::null(), flags: 0, size: code.len(), code: code.as_ptr().cast() };
                let mut module = 0;
                check("vkCreateShaderModule", (self.f.create_module)(self.device, &info, ptr::null(), &mut module))?;
                Ok(module)
            };
            let stage = |stage, module| Stage {
                kind: 18, next: ptr::null(), flags: 0, stage, module, entry: c"main".as_ptr(), constants: ptr::null(),
            };
            let stages = [stage(1, module(vertex)?), stage(16, module(fragment)?)];
            let input = VertexInput {
                kind: 19, next: ptr::null(), flags: 0, binding_count: 0, bindings: ptr::null(), attribute_count: 0, attributes: ptr::null(),
            };
            let assembly = Assembly { kind: 20, next: ptr::null(), flags: 0, topology: 3, restart: 0 };
            let viewports = Viewports {
                kind: 22, next: ptr::null(), flags: 0, viewport_count: 1, viewports: ptr::null(), scissor_count: 1, scissors: ptr::null(),
            };
            let raster = Raster {
                kind: 23, next: ptr::null(), flags: 0, clamp: 0, discard: 0, polygon: 0, cull: 0, front: 0, bias: 0, biases: [0.0; 3], line: 1.0,
            };
            let multisample = Multisample {
                kind: 24, next: ptr::null(), flags: 0, samples: 1, shading: 0, least: 0.0, mask: ptr::null(), to_coverage: 0, to_one: 0,
            };
            // Обычная полупрозрачность: SRC_ALPHA и ONE_MINUS_SRC_ALPHA.
            let targets = [u32::from(blend), 6, 7, 0, 6, 7, 0, 15];
            let blend = Blend { kind: 26, next: ptr::null(), flags: 0, logic: 0, operation: 0, count: 1, targets: &targets, constants: [0.0; 4] };
            let states = [0, 1];
            let dynamic = Dynamic { kind: 27, next: ptr::null(), flags: 0, count: 2, states: states.as_ptr() };
            let formats = PipelineFormats { kind: 1_000_044_002, next: ptr::null(), mask: 0, count: 1, formats: &format, depth: 0, stencil: 0 };
            let info = PipelineInfo {
                kind: 28,
                next: (&raw const formats).cast(),
                flags: 0,
                stage_count: 2,
                stages: stages.as_ptr(),
                vertex: &input,
                assembly: &assembly,
                tessellation: ptr::null(),
                viewports: &viewports,
                raster: &raster,
                multisample: &multisample,
                depth: ptr::null(),
                blend: &blend,
                dynamic: &dynamic,
                layout: self.layout,
                pass: 0,
                subpass: 0,
                base: 0,
                base_index: -1,
            };
            let mut pipeline = 0;
            check("vkCreateGraphicsPipelines", (self.f.create_pipelines)(self.device, 0, 1, &info, ptr::null(), &mut pipeline))?;
            Ok(pipeline)
        }
    }

    unsafe fn begin(&self) -> Outcome {
        let info = BeginInfo { kind: 42, next: ptr::null(), flags: 0, inherit: ptr::null() };
        // SAFETY: см. `bench`.
        check("vkBeginCommandBuffer", unsafe { (self.f.begin)(self.commands, &info) })
    }

    /// Записывает рисование в `scissor` и оставляет картинку в порядке `layout`.
    unsafe fn record(&self, drawing: Drawing, target: Target, scissor: [u32; 4], shift: f32, layout: u32) {
        let (f, commands) = (&self.f, self.commands);
        let turn = |from: (u32, u32, u32), to: (u32, u32, u32)| {
            let info = Barrier {
                kind: 45, next: ptr::null(), from: from.1, to: to.1, old: from.2, new: to.2, families: [u32::MAX; 2], image: target.image, range: COLOR,
            };
            // SAFETY: см. `bench`.
            unsafe { (f.barrier)(commands, from.0, to.0, 0, 0, ptr::null(), 0, ptr::null(), 1, &info) };
        };
        // Этап, доступ, порядок.
        let drawn = (0x400, 0x100, LAYOUT_COLOR);
        let after = if layout == LAYOUT_COPY { (0x1000, 0x800, layout) } else { (0x2000, 0, layout) };
        let [w, h] = target.size;
        let color = Attachment {
            kind: 1_000_044_001, next: ptr::null(), view: target.view, layout: LAYOUT_COLOR, resolve: 0, resolve_view: 0, resolve_layout: 0,
            load: 1, store: 0, clear: [0.0, 0.0, 0.0, 1.0],
        };
        let info = RenderInfo {
            kind: 1_000_044_000, next: ptr::null(), flags: 0, offset: [0; 2], size: target.size, layers: 1, mask: 0, count: 1, colors: &color,
            depth: ptr::null(), stencil: ptr::null(),
        };
        // SAFETY: см. `bench`.
        unsafe {
            turn((0x400, 0, 0), drawn);
            (f.begin_rendering)(commands, &info);
            (f.bind_pipeline)(commands, 0, drawing.pipeline);
            (f.viewport)(commands, 0, 1, &[0.0, 0.0, w as f32, h as f32, 0.0, 1.0]);
            (f.scissor)(commands, 0, 1, &scissor);
            (f.push)(commands, self.layout, 1, 0, 4, &shift);
            (f.draw)(commands, drawing.vertices, drawing.layers, 0, 0);
            (f.end_rendering)(commands);
            turn(drawn, after);
        }
    }

    unsafe fn submit(&self, wait: &[Handle], signal: &[Handle]) -> Outcome {
        let stage = 0x400;
        let commands = self.commands;
        let info = SubmitInfo {
            kind: KIND_SUBMIT,
            next: ptr::null(),
            wait_count: wait.len() as u32,
            waits: wait.as_ptr(),
            stages: &stage,
            command_count: 1,
            commands: (&raw const commands).cast(),
            signal_count: signal.len() as u32,
            signals: signal.as_ptr(),
        };
        // SAFETY: см. `bench`.
        check("vkQueueSubmit", unsafe { (self.f.submit)(self.queue, 1, &info, self.fence) })
    }

    unsafe fn finish(&self) -> Outcome {
        // SAFETY: см. `bench`.
        unsafe {
            check("vkWaitForFences", (self.f.wait_fences)(self.device, 1, &self.fence, 1, HANG))?;
            check("vkResetFences", (self.f.reset_fences)(self.device, 1, &self.fence))
        }
    }

    /// Рисует узор и считает точки, которые вышли не такими, как у процессора.
    unsafe fn compare(&self, drawing: Drawing, linear: bool) -> Outcome<u32> {
        const SIDE: [u32; 2] = [1000, 700];
        /// Край остаётся чёрным: так видно, что очистка и границы тоже работают.
        const EDGE: u32 = 13;
        const VISIBLE_AND_COHERENT: u32 = 2 | 4;
        let [w, h] = SIDE;
        // SAFETY: см. `bench`. Буфер вмещает весь кадр.
        unsafe {
            let target = self.target(SIDE, linear)?;
            let info = BufferInfo {
                kind: 12, next: ptr::null(), flags: 0, size: u64::from(w * h * 4), usage: 2, sharing: 0, family_count: 0, families: ptr::null(),
            };
            let mut buffer = 0;
            check("vkCreateBuffer", (self.f.create_buffer)(self.device, &info, ptr::null(), &mut buffer))?;
            let mut needs = Requirements::default();
            (self.f.buffer_needs)(self.device, buffer, &mut needs);
            let memory = self.allocate(&needs, VISIBLE_AND_COHERENT)?;
            check("vkBindBufferMemory", (self.f.bind_buffer)(self.device, buffer, memory, 0))?;
            let mut points = ptr::null_mut();
            check("vkMapMemory", (self.f.map)(self.device, memory, 0, u64::MAX, 0, &mut points))?;
            self.begin()?;
            self.record(drawing, target, [EDGE, EDGE, w - 2 * EDGE, h - 2 * EDGE], 0.0, LAYOUT_COPY);
            let copy = Copy { offset: 0, row: [0; 2], layers: [1, 0, 0, 1], start: [0; 3], size: [w, h, 1] };
            (self.f.copy)(self.commands, target.image, LAYOUT_COPY, buffer, 1, &copy);
            check("vkEndCommandBuffer", (self.f.end)(self.commands))?;
            self.submit(&[], &[])?;
            self.finish()?;
            let inside = |v: u32, size: u32| (EDGE..size - EDGE).contains(&v);
            let mut wrong = 0;
            for y in 0..h {
                for x in 0..w {
                    let want = if inside(x, w) && inside(y, h) {
                        [(x * 7 + y * 3) as u8, (x ^ y) as u8, (x + y * 5) as u8, 255]
                    } else {
                        [0, 0, 0, 255]
                    };
                    wrong += u32::from(points.add(((y * w + x) * 4) as usize).cast::<[u8; 4]>().read() != want);
                }
            }
            Ok(wrong)
        }
    }

    /// Наносекунд на кадр. Первые доли секунды частота видеокарты ещё растёт, они не в счёт.
    unsafe fn measure(&self, drawing: Drawing, target: Target) -> Outcome<u64> {
        // SAFETY: см. `bench`.
        unsafe {
            self.begin()?;
            self.record(drawing, target, [0, 0, target.size[0], target.size[1]], 0.0, LAYOUT_COPY);
            check("vkEndCommandBuffer", (self.f.end)(self.commands))?;
            let run = |limit: u64| -> Outcome<u64> {
                let (start, mut frames) = (now(), 0);
                loop {
                    self.submit(&[], &[])?;
                    self.finish()?;
                    frames += 1;
                    let spent = now() - start;
                    if spent >= limit && frames >= 3 {
                        return Ok((spent / frames).max(1));
                    }
                }
            };
            run(SECOND * 2 / 5)?;
            run(SECOND * 3 / 2)
        }
    }

    /// Выводит кадры в окно без ожидания экрана и считает, сколько их успевает за секунду.
    unsafe fn show(&self, window: &mut Window, surface: *const Surface) -> Outcome {
        const MAILBOX: u32 = 1;
        let f = &self.f;
        let info = SwapchainInfo {
            kind: 1_000_001_000,
            next: ptr::null(),
            flags: 0,
            surface,
            min_images: 4,
            format: BGRA8,
            color_space: 0,
            size: SIZE,
            layers: 1,
            usage: 0x10,
            sharing: 0,
            family_count: 0,
            families: ptr::null(),
            transform: 1,
            composite: COMPOSITE_OPAQUE,
            mode: MAILBOX,
            clipped: 1,
            old: 0,
        };
        // SAFETY: см. `bench`.
        unsafe {
            let mut chain = 0;
            check("vkCreateSwapchainKHR", (f.create_swapchain)(self.device, &info, ptr::null(), &mut chain))?;
            let mut images = [0; MOST_IMAGES];
            let mut count = MOST_IMAGES as u32;
            check("vkGetSwapchainImagesKHR", (f.images)(self.device, chain, &mut count, images.as_mut_ptr()))?;
            let mut targets = [Target { image: 0, view: 0, size: SIZE }; MOST_IMAGES];
            let mut ready = [0; MOST_IMAGES];
            let semaphore = SemaphoreInfo { kind: 9, next: ptr::null(), flags: 0 };
            let mut free = 0;
            check("vkCreateSemaphore", (f.create_semaphore)(self.device, &semaphore, ptr::null(), &mut free))?;
            for i in 0..count as usize {
                targets[i].image = images[i];
                targets[i].view = self.view(images[i], BGRA8)?;
                check("vkCreateSemaphore", (f.create_semaphore)(self.device, &semaphore, ptr::null(), &mut ready[i]))?;
            }
            // Рисование лёгкое, чтобы всё упиралось в вывод кадра.
            let pipeline = self.pipeline(shader!("show.vert"), shader!("show.frag"), BGRA8, false)?;
            let drawing = Drawing { pipeline, vertices: 3, layers: 1 };
            let opened = now();
            let (mut start, mut frames, mut warm) = (now(), 0u64, true);
            loop {
                window.dispatch();
                let mut index = 0;
                check("vkAcquireNextImageKHR", (f.acquire)(self.device, chain, 3 * SECOND, free, 0, &mut index))?;
                let target = targets[index as usize];
                self.begin()?;
                self.record(drawing, target, [0, 0, target.size[0], target.size[1]], ((now() - opened) / 1_000_000) as f32 / 1000.0, LAYOUT_PRESENT);
                check("vkEndCommandBuffer", (f.end)(self.commands))?;
                self.submit(&[free], &ready[index as usize..][..1])?;
                let info = PresentInfo {
                    kind: 1_000_001_001,
                    next: ptr::null(),
                    wait_count: 1,
                    waits: &ready[index as usize],
                    count: 1,
                    chains: &chain,
                    images: &index,
                    results: ptr::null_mut(),
                };
                let shown = (f.present)(self.queue, &info);
                if shown < 0 {
                    return Err(Failure("vkQueuePresentKHR", shown));
                }
                self.finish()?;
                frames += 1;
                let spent = now() - start;
                if warm && spent > SECOND / 2 {
                    (start, frames, warm) = (now(), 0, false);
                } else if !warm && spent > 5 * SECOND / 2 {
                    // Последнее число: ушёл ли кадр буфером видеокарты, без копии в обычную память.
                    say(format_args!("window {} {}", frames * SECOND / spent, u32::from(ours(chain).is_some())));
                    break;
                }
            }
            check("vkDeviceWaitIdle", (f.idle)(self.device))
        }
    }
}

/// Окно Wayland. Протокол xdg-shell описан только до нужных запросов.
struct Window {
    wl: Wayland,
    dispatch: unsafe extern "C" fn(Object) -> c_int,
    display: Object,
    surface: Object,
    shell: Object,
    globals: [u32; 2],
    configured: bool,
    shell_type: Interface,
    surface_type: Interface,
    top_type: Interface,
    messages: [Message; 17],
    /// Типы аргументов, а после них пустые места для запросов без объектов.
    types: [*const Interface; 8],
}

static mut WINDOW: mem::MaybeUninit<Window> = mem::MaybeUninit::zeroed();

struct Events([*const c_void; 2]);
// SAFETY: указатели ведут на функции.
unsafe impl Sync for Events {}
static GLOBALS: Events = Events([on_name as *const c_void, on_gone as *const c_void]);
static PINGS: Events = Events([on_ping as *const c_void, ptr::null()]);
static CONFIGURES: Events = Events([on_configure as *const c_void, ptr::null()]);
static SIZES: Events = Events([on_size as *const c_void, on_close as *const c_void]);

unsafe extern "C" fn on_name(window: *mut Window, _: Object, name: u32, interface: *const c_char, _: u32) {
    // SAFETY: libwayland возвращает наш указатель и строку с нулём.
    unsafe {
        match CStr::from_ptr(interface).to_bytes() {
            b"wl_compositor" => (*window).globals[0] = name,
            b"xdg_wm_base" => (*window).globals[1] = name,
            _ => {}
        }
    }
}
unsafe extern "C" fn on_gone(_: *mut Window, _: Object, _: u32) {}
unsafe extern "C" fn on_ping(window: *mut Window, shell: Object, serial: u32) {
    // SAFETY: 3 — это `pong`.
    unsafe { ((*window).wl.marshal)(shell, 3, ptr::null(), 1, 0, serial) };
}
unsafe extern "C" fn on_configure(window: *mut Window, surface: Object, serial: u32) {
    // SAFETY: 4 — это `ack_configure`.
    unsafe {
        ((*window).wl.marshal)(surface, 4, ptr::null(), 1, 0, serial);
        (*window).configured = true;
    }
}
/// Размер от композитора не нужен: на всех телефонах меряется одинаковое окно.
unsafe extern "C" fn on_size(_: *mut Window, _: Object, _: i32, _: i32, _: Object) {}
unsafe extern "C" fn on_close(_: *mut Window, _: Object) {}

impl Window {
    /// `None`, если окна показывать некому.
    unsafe fn open() -> Option<&'static mut Self> {
        const NOW: c_int = 2;
        // SAFETY: номера запросов и подписи взяты из wayland.xml и xdg-shell.xml, окно не перемещается.
        unsafe {
            let wl = Wayland::open()?;
            let library = dlopen(c"libwayland-client.so.0".as_ptr(), NOW);
            let find = |name: &CStr| {
                let found = dlsym(library, name.as_ptr());
                (!found.is_null()).then_some(found)
            };
            let connect: unsafe extern "C" fn(*const c_char) -> Object = mem::transmute(find(c"wl_display_connect")?);
            let roundtrip: unsafe extern "C" fn(Object) -> c_int = mem::transmute(find(c"wl_display_roundtrip")?);
            let dispatch: unsafe extern "C" fn(Object) -> c_int = mem::transmute(find(c"wl_display_dispatch_pending")?);
            let compositor_type: *const Interface = find(c"wl_compositor_interface")?.cast();
            let wl_surface_type: *const Interface = find(c"wl_surface_interface")?.cast();
            let display = connect(ptr::null());
            if display.is_null() {
                return None;
            }

            let this: *mut Self = (&raw mut WINDOW).cast();
            (&raw mut (*this).wl).write(wl);
            (&raw mut (*this).dispatch).write(dispatch);
            let window = &mut *this;
            window.display = display;
            window.describe(wl_surface_type);
            let empty = ptr::null_mut::<c_void>();
            let data: Object = this.cast();
            let registry = (wl.marshal)(display, 1, wl.registry, 1, 0, empty);
            (wl.listen)(registry, GLOBALS.0.as_ptr().cast(), data);
            roundtrip(display);
            let [compositor, shell] = window.globals;
            if compositor == 0 || shell == 0 {
                return None;
            }
            let bind = |name: u32, interface: *const Interface, version: u32| {
                (wl.marshal)(registry, 0, interface, version, 0, name, (*interface).name, version, empty)
            };
            let compositor = bind(compositor, compositor_type, 4);
            window.shell = bind(shell, &window.shell_type, 1);
            (wl.listen)(window.shell, PINGS.0.as_ptr().cast(), data);
            window.surface = (wl.marshal)(compositor, 0, wl_surface_type, 4, 0, empty);
            let xdg = (wl.marshal)(window.shell, 2, &raw const window.surface_type, 1, 0, empty, window.surface);
            (wl.listen)(xdg, CONFIGURES.0.as_ptr().cast(), data);
            let top = (wl.marshal)(xdg, 1, &raw const window.top_type, 1, 0, empty);
            (wl.listen)(top, SIZES.0.as_ptr().cast(), data);
            let none = ptr::null::<Interface>();
            for request in [2, 3] {
                (wl.marshal)(top, request, none, 1, 0, c"gpubench".as_ptr());
            }
            // В точках окно вдвое меньше кадра и помещается на экран.
            const BUFFER_SCALE: u32 = 8;
            (wl.marshal)(window.surface, BUFFER_SCALE, none, 4, 0, 2 as c_int);
            const COMMIT: u32 = 6;
            (wl.marshal)(window.surface, COMMIT, none, 4, 0);
            for _ in 0..10 {
                if roundtrip(display) < 0 || window.configured {
                    break;
                }
            }
            window.configured.then_some(window)
        }
    }

    /// Описания запросов и событий для libwayland. Важны порядок и подписи.
    fn describe(&mut self, surface: *const Interface) {
        self.types = [ptr::null(); 8];
        self.types[..3].copy_from_slice(&[&self.surface_type, surface, &self.top_type]);
        let types = |first: usize| &raw const self.types[first];
        let none = types(3);
        let message = |name: &'static CStr, signature: &'static CStr, types| Message { name: name.as_ptr(), signature: signature.as_ptr(), types };
        self.messages = [
            // xdg_wm_base: четыре запроса и событие.
            message(c"destroy", c"", none),
            message(c"create_positioner", c"n", none),
            message(c"get_xdg_surface", c"no", types(0)),
            message(c"pong", c"u", none),
            message(c"ping", c"u", none),
            // xdg_surface: пять запросов и событие.
            message(c"destroy", c"", none),
            message(c"get_toplevel", c"n", types(2)),
            message(c"get_popup", c"n?oo", none),
            message(c"set_window_geometry", c"iiii", none),
            message(c"ack_configure", c"u", none),
            message(c"configure", c"u", none),
            // xdg_toplevel: четыре запроса и два события.
            message(c"destroy", c"", none),
            message(c"set_parent", c"?o", none),
            message(c"set_title", c"s", none),
            message(c"set_app_id", c"s", none),
            message(c"configure", c"iia", none),
            message(c"close", c"", none),
        ];
        let describe = |name: &'static CStr, first: usize, requests: usize, events: usize| Interface {
            name: name.as_ptr(),
            version: 1,
            request_count: requests as c_int,
            requests: &raw const self.messages[first],
            event_count: events as c_int,
            events: &raw const self.messages[first + requests],
        };
        let all = [describe(c"xdg_wm_base", 0, 4, 1), describe(c"xdg_surface", 5, 5, 1), describe(c"xdg_toplevel", 11, 4, 2)];
        [self.shell_type, self.surface_type, self.top_type] = all;
    }

    unsafe fn dispatch(&mut self) {
        // SAFETY: соединение открыто в `open`.
        unsafe { (self.dispatch)(self.display) };
    }
}
