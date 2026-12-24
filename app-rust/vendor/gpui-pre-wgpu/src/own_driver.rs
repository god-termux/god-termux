//! A Vulkan driver of our own instead of the one in the phone's firmware.
//!
//! Android's Vulkan loader only knows the system driver, so this one is opened directly and
//! presents to the window by itself. Any trouble returns the system driver: a failure to open,
//! a lost device, frames that do not reach the window, and, on the next start, a crash.
//! Crashes are seen by a mark next to the settings, see [`Trial`].
use ash::vk;
use parking_lot::Mutex;
use std::ffi::{CStr, CString, c_char};
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};
use wgpu::hal::{api::Vulkan, vulkan};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// The system driver is chosen.
    Off,
    /// Chosen, but has not shown a frame yet.
    Opening,
    Works,
    /// Chosen, but had trouble: the system driver is used.
    Refused,
}

/// Points in the mark that turn the driver off.
const REFUSE: u32 = 2;
/// So long on the screen, and a crash is not blamed on the driver.
const HEALTHY: Duration = Duration::from_secs(60);
/// A still screen may draw no more than this.
const FIRST_FRAMES: u32 = 2;
/// Frames in a row that did not reach the window.
const MISSED: u32 = 30;

/// The mark is a file with the driver's path and its points. It is there while the driver is on
/// trial, so what a crash leaves is read by the next start: [`REFUSE`] points if no frame was
/// shown, one more than before if the app died within [`HEALTHY`].
struct Trial {
    mark: PathBuf,
    driver: PathBuf,
    before: u32,
}

impl Trial {
    fn new(mark: PathBuf, driver: &Path) -> Self {
        let before = std::fs::read_to_string(&mark)
            .ok()
            .and_then(|text| {
                let (path, points) = text.trim_end().rsplit_once('\n')?;
                (Path::new(path) == driver).then(|| points.parse().ok())?
            })
            .unwrap_or(0);
        Self { mark, driver: driver.to_owned(), before }
    }

    fn refused(&self) -> bool {
        self.before >= REFUSE
    }

    fn write(&self, points: u32) -> std::io::Result<()> {
        std::fs::write(&self.mark, format!("{}\n{points}\n", self.driver.display()))
    }

    fn clear(&self) {
        let _ = std::fs::remove_file(&self.mark);
    }
}

struct Driver {
    chosen: Option<PathBuf>,
    state: State,
    /// Some driver, ours or the system one, has been opened.
    opened: bool,
    trial: Option<Trial>,
    shown: u32,
    missed: u32,
    since: Option<Instant>,
}

static DRIVER: Mutex<Driver> = Mutex::new(Driver {
    chosen: None,
    state: State::Off,
    opened: false,
    trial: None,
    shown: 0,
    missed: 0,
    since: None,
});
/// The open GPU must be closed and opened with another driver.
static SWITCH: AtomicBool = AtomicBool::new(false);

fn mark() -> Option<PathBuf> {
    Some(crate::CONFIG.get()?.with_extension("trying"))
}

/// Mali generation of this device as the system driver tells it, such as 9 for Valhall v9.
pub fn system_mali_generation() -> Option<u32> {
    const ARM: u32 = 0x13b5;
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN,
        flags: wgpu::InstanceFlags::empty(),
        backend_options: wgpu::BackendOptions::default(),
        memory_budget_thresholds: wgpu::MemoryBudgetThresholds::default(),
        display: None,
    });
    let adapters = gpui::block_on(instance.enumerate_adapters(wgpu::Backends::VULKAN));
    let gpu = adapters.iter().map(|adapter| adapter.get_info()).find(|gpu| gpu.vendor == ARM)?;
    log::info!("own driver: {} is {:#010x}", gpu.name, gpu.device);
    Some(gpu.device >> 28)
}

pub fn state() -> State {
    DRIVER.lock().state
}

/// Chooses the driver at `path`, or the system one. An open GPU changes on the next frame.
/// `again` forgets the trouble the driver had.
pub fn choose(path: Option<PathBuf>, again: bool) {
    let mut driver = DRIVER.lock();
    if driver.chosen == path && !again {
        return;
    }
    let before = driver.state;
    driver.state = match (&path, mark()) {
        (Some(path), Some(mark)) => {
            let trial = Trial::new(mark, path);
            if again {
                trial.clear();
            }
            if trial.refused() && !again {
                log::warn!("own driver: had trouble before, using the system one");
                State::Refused
            } else {
                State::Opening
            }
        }
        _ => State::Off,
    };
    driver.chosen = path;
    let ours = |state| matches!(state, State::Opening | State::Works);
    if driver.opened && (ours(before) || ours(driver.state)) {
        SWITCH.store(true, Relaxed);
    }
}

pub(crate) fn switching() -> bool {
    SWITCH.load(Relaxed)
}

pub(crate) fn instance(flags: wgpu::InstanceFlags) -> Option<wgpu::Instance> {
    SWITCH.store(false, Relaxed);
    let path = {
        let mut driver = DRIVER.lock();
        driver.opened = true;
        driver.trial = None;
        if !matches!(driver.state, State::Opening | State::Works) {
            return None;
        }
        let path = driver.chosen.clone()?;
        let trial = Trial::new(mark()?, &path);
        // Without the mark a crash would repeat on every start.
        if let Err(error) = trial.write(REFUSE) {
            log::error!("own driver: {:?}: {error}", trial.mark);
            driver.state = State::Refused;
            return None;
        }
        driver.state = State::Opening;
        driver.trial = Some(trial);
        (driver.shown, driver.missed, driver.since) = (0, 0, None);
        path
    };
    let started = Instant::now();
    // Safety: the file is a Vulkan driver the app has unpacked itself.
    match unsafe { open(&path, flags) } {
        Ok(instance) => {
            log::info!("own driver: {path:?} opened in {} ms", started.elapsed().as_millis());
            Some(instance)
        }
        Err(error) => {
            give_up(&format!("{error:#}"));
            None
        }
    }
}

/// Goes back to the system driver for good. False if it was in use already.
pub(crate) fn give_up(reason: &str) -> bool {
    let mut driver = DRIVER.lock();
    if !matches!(driver.state, State::Opening | State::Works) {
        return false;
    }
    log::error!("own driver: {reason}; using the system one");
    driver.state = State::Refused;
    if let Some(trial) = driver.trial.take() {
        let _ = trial.write(REFUSE);
    }
    true
}

pub(crate) fn frame_shown() {
    let mut driver = DRIVER.lock();
    driver.missed = 0;
    let Some(trial) = &driver.trial else {
        // The window was hidden before the first frames.
        if driver.state == State::Opening {
            driver.state = State::Works;
        }
        return;
    };
    match driver.since {
        None => {
            if driver.shown + 1 < FIRST_FRAMES {
                driver.shown += 1;
                return;
            }
            log::info!("own driver: works");
            let _ = trial.write(trial.before + 1);
            driver.state = State::Works;
            driver.since = Some(Instant::now());
        }
        Some(since) if since.elapsed() >= HEALTHY => {
            trial.clear();
            driver.trial = None;
        }
        Some(_) => {}
    }
}

/// The window took no frame.
pub(crate) fn frame_missed() {
    let missed = {
        let mut driver = DRIVER.lock();
        driver.missed += 1;
        driver.missed
    };
    if missed >= MISSED && give_up("frames do not reach the window") {
        SWITCH.store(true, Relaxed);
    }
}

/// The renderer cannot recover from its errors.
pub(crate) fn failed(error: &str) {
    if give_up(error) {
        SWITCH.store(true, Relaxed);
    }
}

/// The window went away in good order: the app may be killed now, and that is no crash.
pub(crate) fn hidden() {
    if let Some(trial) = DRIVER.lock().trial.take() {
        trial.clear();
    }
}

unsafe fn open(path: &Path, flags: wgpu::InstanceFlags) -> anyhow::Result<wgpu::Instance> {
    let name = CString::new(path.as_os_str().as_bytes())?;
    let driver = unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_NOW) };
    if driver.is_null() {
        let reason = unsafe { libc::dlerror() };
        anyhow::ensure!(!reason.is_null(), "cannot open {path:?}");
        anyhow::bail!("{}", unsafe { CStr::from_ptr(reason) }.to_string_lossy());
    }
    let symbol = |name: &CStr| {
        let symbol = unsafe { libc::dlsym(driver, name.as_ptr()) };
        anyhow::ensure!(!symbol.is_null(), "no {name:?} in the driver");
        Ok(symbol)
    };
    let negotiate: unsafe extern "system" fn(*mut u32) -> vk::Result =
        unsafe { std::mem::transmute(symbol(c"vk_icdNegotiateLoaderICDInterfaceVersion")?) };
    let mut version = 5;
    unsafe { negotiate(&mut version) }.result()?;
    let get_instance_proc_addr: vk::PFN_vkGetInstanceProcAddr =
        unsafe { std::mem::transmute(symbol(c"vk_icdGetInstanceProcAddr")?) };
    let entry = unsafe { ash::Entry::from_static_fn(ash::StaticFn { get_instance_proc_addr }) };

    // PanVK has not passed the conformance tests.
    let flags = flags | wgpu::InstanceFlags::ALLOW_UNDERLYING_NONCOMPLIANT_ADAPTER;
    let api = vk::API_VERSION_1_3;
    let extensions = vulkan::Instance::desired_extensions(&entry, api, flags)?;
    let names: Vec<*const c_char> = extensions.iter().map(|name| name.as_ptr()).collect();
    let app = vk::ApplicationInfo::default().application_name(c"gpui").api_version(api);
    let info = vk::InstanceCreateInfo::default().application_info(&app).enabled_extension_names(&names);
    let raw = unsafe { entry.create_instance(&info, None) }?;
    let budget = wgpu::MemoryBudgetThresholds::default();
    let instance =
        unsafe { vulkan::Instance::from_raw(entry, raw, api, 35, None, extensions, flags, budget, false, None) }?;
    Ok(unsafe { wgpu::Instance::from_hal::<Vulkan>(instance) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crashes_turn_the_driver_off_until_it_changes() {
        let mark = std::env::temp_dir().join(format!("own-driver-{}", std::process::id()));
        let trial = |driver: &str| Trial::new(mark.clone(), Path::new(driver));
        assert!(!trial("/a b/one.so").refused());

        // Died before the first frame.
        trial("/a b/one.so").write(REFUSE).unwrap();
        assert!(trial("/a b/one.so").refused());
        assert!(!trial("/a b/two.so").refused());

        // Died soon after it, twice.
        trial("/two.so").clear();
        for died in [1, 2] {
            let now = trial("/two.so");
            assert!(!now.refused());
            now.write(now.before + 1).unwrap();
            assert_eq!(trial("/two.so").before, died);
        }
        assert!(trial("/two.so").refused());

        trial("/two.so").clear();
        assert!(!trial("/two.so").refused());
    }
}
