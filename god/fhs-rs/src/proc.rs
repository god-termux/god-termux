//! Замена общесистемным файлам `/proc`, которые Android не даёт читать приложениям.
//!
//! Без `/proc/stat` не запускаются btop и top, без `/proc/uptime` и `/proc/loadavg` — uptime.
//! Те же сведения открыты в других местах: простой каждого ядра лежит в `/sys`, остальное отдают
//! `sysinfo`, `uname` и часы. Закрытые папки с устройствами выглядят пустыми. Подстановка включается, только когда настоящий файл не открылся.
use crate::sys::*;
use core::ffi::{c_char, c_int, c_long, c_void};
use core::sync::atomic::{AtomicU64, Ordering::Relaxed};

const SYS_LSEEK: c_long = 62;
const SYS_CLOCK_GETTIME: c_long = 113;
const SYS_UNAME: c_long = 160;
const SYS_SYSINFO: c_long = 179;
const SYS_MEMFD_CREATE: c_long = 279;
const MFD_CLOEXEC: c_long = 1;

const CLOCK_REALTIME: c_long = 0;
const CLOCK_MONOTONIC: c_long = 1;
const CLOCK_BOOTTIME: c_long = 7;
/// Микросекунд в одном такте: Linux отдаёт программам сотые доли секунды.
const TICK: u64 = 10_000;
const MOST_CORES: u32 = 64;

#[derive(Clone, Copy)]
#[repr(u64)]
pub enum File {
    Stat = 1,
    Uptime,
    LoadAvg,
    Version,
}

impl File {
    /// Файл с этим путём, если его умеем заменить.
    pub unsafe fn from_path(path: *const c_char) -> Option<Self> {
        if !unsafe { c_starts_with(path, b"/proc/") } {
            return None;
        }
        match unsafe { c_slice(path.add(6)) } {
            b"stat" => Some(Self::Stat),
            b"uptime" => Some(Self::Uptime),
            b"loadavg" => Some(Self::LoadAvg),
            b"version" => Some(Self::Version),
            _ => None,
        }
    }

    /// То же, но только сразу после отказа в доступе.
    unsafe fn refused(path: *const c_char) -> Option<Self> {
        if get_errno() == EACCES { unsafe { Self::from_path(path) } } else { None }
    }

    fn write(self, out: &mut Text) -> bool {
        match self {
            Self::Stat => stat(out),
            Self::Uptime => uptime(out),
            Self::LoadAvg => load_average(out),
            Self::Version => version(out),
        }
    }
}

/// Текст в буфере на стеке. Лишнее отбрасывается.
struct Text {
    bytes: [u8; 8192],
    len: usize,
}

impl Text {
    const fn new() -> Self {
        Self { bytes: [0; 8192], len: 0 }
    }
    fn push(&mut self, part: &[u8]) -> &mut Self {
        let n = part.len().min(self.bytes.len() - self.len);
        self.bytes[self.len..self.len + n].copy_from_slice(&part[..n]);
        self.len += n;
        self
    }
    fn number(&mut self, mut value: u64) -> &mut Self {
        let mut digits = [0; 20];
        let mut at = digits.len();
        loop {
            at -= 1;
            digits[at] = b'0' + (value % 10) as u8;
            value /= 10;
            if value == 0 {
                break;
            }
        }
        self.push(&digits[at..])
    }
    /// Число с двумя знаками после точки, заданное в сотых.
    fn hundredths(&mut self, value: u64) -> &mut Self {
        self.number(value / 100).push(b".").push(&[b'0' + (value / 10 % 10) as u8, b'0' + (value % 10) as u8])
    }
}

/// Часы в микросекундах.
fn clock(id: c_long) -> u64 {
    let mut t = timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: ядро только заполняет структуру.
    unsafe { raw_syscall6(SYS_CLOCK_GETTIME, id, (&raw mut t) as c_long, 0, 0, 0, 0) };
    t.tv_sec as u64 * 1_000_000 + t.tv_nsec as u64 / 1000
}

/// Число из маленького файла `/sys`.
fn read_number(path: &Text) -> Option<u64> {
    let mut bytes = [0u8; 32];
    // SAFETY: путь оканчивается нулём, буфер живёт до конца вызова.
    let len = unsafe {
        let flags = (O_RDONLY | O_CLOEXEC) as c_long;
        let fd = raw_syscall6(SYS_openat, AT_FDCWD as c_long, path.bytes.as_ptr() as c_long, flags, 0, 0, 0);
        if fd < 0 {
            return None;
        }
        let len = raw_syscall6(SYS_read, fd, bytes.as_mut_ptr() as c_long, bytes.len() as c_long, 0, 0, 0);
        raw_syscall6(SYS_close, fd, 0, 0, 0, 0, 0);
        len
    };
    let digits = bytes.get(..usize::try_from(len).ok()?)?;
    let end = digits.iter().position(|b| !b.is_ascii_digit()).unwrap_or(digits.len());
    if end == 0 {
        return None;
    }
    Some(digits[..end].iter().fold(0u64, |n, b| n.wrapping_mul(10).wrapping_add(u64::from(b - b'0'))))
}

/// Сколько микросекунд ядро простояло с загрузки. `None`, если такого ядра нет.
fn idle(core: u32) -> Option<u64> {
    let mut total = None;
    for state in 0..16 {
        let mut path = Text::new();
        path.push(b"/sys/devices/system/cpu/cpu").number(core.into()).push(b"/cpuidle/state").number(state).push(b"/time\0");
        match read_number(&path) {
            Some(time) => total = Some(total.unwrap_or(0) + time),
            None => break,
        }
    }
    total
}

/// Выключенное ядро Linux в `/proc/stat` не показывает.
fn online(core: u32) -> bool {
    let mut path = Text::new();
    path.push(b"/sys/devices/system/cpu/cpu").number(core.into()).push(b"/online\0");
    read_number(&path) != Some(0)
}

/// Вся занятость записана в первый столбец: кто занял ядро, программы или система, Android не говорит.
fn stat(out: &mut Text) -> bool {
    let mut cores = [(0u64, 0u64); MOST_CORES as usize];
    let (mut busy, mut free, mut found) = (0, 0, 0u64);
    for core in 0..MOST_CORES {
        let Some(idle) = idle(core) else { break };
        // Эти часы, как и счётчики простоя, во сне телефона стоят.
        let work = clock(CLOCK_MONOTONIC).saturating_sub(idle) / TICK;
        let idle = idle / TICK;
        if online(core) {
            cores[core as usize] = (work + 1, idle);
            (busy, free) = (busy + work, free + idle);
            found += 1;
        }
    }
    if found == 0 {
        return false;
    }
    let line = |out: &mut Text, busy: u64, free: u64| {
        out.push(b" ").number(busy).push(b" 0 0 ").number(free).push(b" 0 0 0 0 0 0\n");
    };
    out.push(b"cpu ");
    line(out, busy, free);
    for (core, &(work, idle)) in cores.iter().enumerate().filter(|(_, core)| core.0 > 0) {
        out.push(b"cpu").number(core as u64);
        line(out, work - 1, idle);
    }
    let started = clock(CLOCK_REALTIME).saturating_sub(clock(CLOCK_BOOTTIME)) / 1_000_000;
    out.push(b"intr 0\nctxt 0\nbtime ").number(started);
    out.push(b"\nprocesses 0\nprocs_running 1\nprocs_blocked 0\nsoftirq 0\n");
    true
}

fn uptime(out: &mut Text) -> bool {
    let free: u64 = (0..MOST_CORES).map_while(idle).sum();
    out.hundredths(clock(CLOCK_BOOTTIME) / TICK).push(b" ").hundredths(free / TICK).push(b"\n");
    true
}

/// Средняя нагрузка в долях 1/65536 и число процессов.
fn system_load() -> Option<([u64; 3], u16)> {
    // struct sysinfo: время, три нагрузки, шесть размеров памяти, число процессов.
    let mut info = [0u64; 16];
    // SAFETY: буфер больше структуры ядра (112 байт).
    let result = unsafe { raw_syscall6(SYS_SYSINFO, info.as_mut_ptr() as c_long, 0, 0, 0, 0, 0) };
    (result == 0).then(|| ([info[1], info[2], info[3]], info[10] as u16))
}

fn load_average(out: &mut Text) -> bool {
    let Some((load, processes)) = system_load() else { return false };
    for value in load {
        out.hundredths(value * 100 / 65536).push(b" ");
    }
    out.push(b"1/").number(processes.into()).push(b" 1\n");
    true
}

fn version(out: &mut Text) -> bool {
    // struct utsname: шесть строк по 65 байт.
    let mut names = [0u8; 65 * 6];
    // SAFETY: буфер равен структуре ядра.
    if unsafe { raw_syscall6(SYS_UNAME, names.as_mut_ptr() as c_long, 0, 0, 0, 0, 0) } != 0 {
        return false;
    }
    let field = |i: usize| {
        let name = &names[65 * i..65 * (i + 1)];
        &name[..name.iter().position(|&b| b == 0).unwrap_or(65)]
    };
    out.push(field(0)).push(b" version ").push(field(2)).push(b" ").push(field(3)).push(b"\n");
    true
}

/// Открытые замены: номер дескриптора и вид файла. Программы вроде top не закрывают `/proc/stat`,
/// а перематывают его и ждут новых чисел.
static OPEN: [AtomicU64; 16] = [const { AtomicU64::new(0) }; 16];

fn fill(fd: c_long, file: File) -> bool {
    let mut text = Text::new();
    if !file.write(&mut text) {
        return false;
    }
    // SAFETY: пишет в собственный memfd из живого буфера.
    unsafe {
        let len = text.len as c_long;
        raw_syscall6(SYS_pwrite64, fd, text.bytes.as_ptr() as c_long, len, 0, 0, 0) == len
            && raw_syscall6(SYS_ftruncate, fd, len, 0, 0, 0, 0) == 0
    }
}

/// Папки с устройствами, на отказ в которых `std::filesystem` завершает программу.
const HIDDEN: [&[u8]; 5] =
    [b"/sys/devices", b"/sys/class/net", b"/sys/class/power_supply", b"/sys/class/thermal", b"/sys/block"];

/// Пустая папка вместо закрытой: программа видит компьютер без этих устройств.
unsafe fn open_empty(path: *const c_char, flags: c_int) -> c_int {
    // SAFETY: путь пришёл от программы, `fmap` пишет не больше PATH_MAX байт.
    unsafe {
        if path.is_null() || get_errno() != EACCES {
            return -1;
        }
        let name = c_slice(path);
        let name = name.strip_suffix(b"/").unwrap_or(name);
        if !HIDDEN.contains(&name) {
            return -1;
        }
        let mut place = [0 as c_char; PATH_MAX];
        let empty = crate::fhsmap::fmap(c"/var/empty".as_ptr(), place.as_mut_ptr());
        let fd = raw_syscall6(SYS_openat, AT_FDCWD as c_long, empty as c_long, flags.into(), 0, 0, 0);
        if fd < 0 { -1 } else { fd as c_int }
    }
}

/// Дескриптор с заменой вместо файла, который не открылся, или `-1` с прежней ошибкой.
pub unsafe fn open(path: *const c_char, flags: c_int) -> c_int {
    if flags & O_DIRECTORY != 0 {
        return unsafe { open_empty(path, flags) };
    }
    let Some(file) = (unsafe { File::refused(path) }) else { return -1 };
    if flags & O_ACCMODE != O_RDONLY {
        return -1;
    }
    // SAFETY: имя оканчивается нулём.
    let fd = unsafe { raw_syscall6(SYS_MEMFD_CREATE, c"god-proc".as_ptr() as c_long, MFD_CLOEXEC, 0, 0, 0, 0) };
    if fd < 0 {
        return -1;
    }
    if !fill(fd, file) {
        // SAFETY: дескриптор открыт строкой выше и больше никому не известен.
        unsafe { raw_syscall6(SYS_close, fd, 0, 0, 0, 0, 0) };
        return -1;
    }
    // Старая запись с тем же номером осталась от закрытого файла.
    let entry = (fd as u64) << 8 | file as u64;
    let slot = OPEN.iter().find(|s| s.load(Relaxed) >> 8 == fd as u64 && s.load(Relaxed) != 0);
    if let Some(slot) = slot.or_else(|| OPEN.iter().find(|s| s.load(Relaxed) == 0)) {
        slot.store(entry, Relaxed);
    }
    fd as c_int
}

/// Обновляет числа, когда программа вернулась к началу замены.
pub fn rewound(fd: c_int) {
    let found = OPEN.iter().map(|s| s.load(Relaxed)).find(|&s| s != 0 && s >> 8 == fd as u64);
    let file = match found.map(|s| s & 0xff) {
        Some(1) => File::Stat,
        Some(2) => File::Uptime,
        Some(3) => File::LoadAvg,
        _ => return,
    };
    // Под этим номером мог открыться другой файл.
    let mut name = [0u8; 32];
    let mut path = Text::new();
    path.push(b"/proc/self/fd/").number(fd as u64).push(b"\0");
    // SAFETY: путь оканчивается нулём, буфер живёт до конца вызова.
    let len = unsafe {
        raw_syscall6(SYS_readlinkat, AT_FDCWD as c_long, path.bytes.as_ptr() as c_long, name.as_mut_ptr() as c_long, 32, 0, 0)
    };
    if len > 0 && name.starts_with(b"/memfd:god-proc") {
        fill(fd.into(), file);
    }
}

/// Ответ `access` для файла, который можно заменить.
pub unsafe fn readable(path: *const c_char, mode: c_int) -> bool {
    const R_OK: c_int = 4;
    mode & !R_OK == 0 && unsafe { File::refused(path) }.is_some()
}

unsafe extern "C" {
    fn fileno(stream: *mut c_void) -> c_int;
}

/// glibc читает `/proc/loadavg` внутри себя, мимо перехвата `open`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn getloadavg(out: *mut f64, count: c_int) -> c_int {
    let Some((load, _)) = system_load() else { return -1 };
    let count = count.clamp(0, 3) as usize;
    for (i, value) in load[..count].iter().enumerate() {
        // SAFETY: у программы есть место под `count` чисел.
        unsafe { *out.add(i) = *value as f64 / 65536.0 };
    }
    count as c_int
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rewind(stream: *mut c_void) {
    type Real = unsafe extern "C" fn(*mut c_void);
    static REAL: core::sync::atomic::AtomicPtr<c_void> = core::sync::atomic::AtomicPtr::new(core::ptr::null_mut());
    // SAFETY: подпись совпадает с rewind из glibc.
    unsafe {
        rewound_stream(stream);
        let real: Real = core::mem::transmute(crate::glibc_io::load_sym(&REAL, c"rewind".as_ptr()));
        real(stream);
    }
}

/// У потока в памяти нет дескриптора, и `fileno` портит `errno`.
unsafe fn rewound_stream(stream: *mut c_void) {
    let saved = get_errno();
    // SAFETY: поток пришёл от программы.
    let fd = unsafe { fileno(stream) };
    if fd >= 0 {
        rewound(fd);
    }
    set_errno(saved);
}

unsafe fn seek_stream(real: *mut c_void, stream: *mut c_void, offset: c_long, whence: c_int) -> c_int {
    // SAFETY: fseek, fseeko и fseeko64 на AArch64 имеют одну подпись.
    unsafe {
        if offset == 0 && whence == 0 {
            rewound_stream(stream);
        }
        let real: unsafe extern "C" fn(*mut c_void, c_long, c_int) -> c_int = core::mem::transmute(real);
        real(stream, offset, whence)
    }
}

macro_rules! seek_stream_hooks {
    ($($name:ident $symbol:literal),*) => {$(
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $name(stream: *mut c_void, offset: c_long, whence: c_int) -> c_int {
            static REAL: core::sync::atomic::AtomicPtr<c_void> = core::sync::atomic::AtomicPtr::new(core::ptr::null_mut());
            // SAFETY: имя принадлежит функции glibc с этой же подписью.
            unsafe { seek_stream(crate::glibc_io::load_sym(&REAL, $symbol.as_ptr()), stream, offset, whence) }
        }
    )*};
}
seek_stream_hooks!(fseek c"fseek", fseeko c"fseeko", fseeko64 c"fseeko64");

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lseek(fd: c_int, offset: c_long, whence: c_int) -> c_long {
    if offset == 0 && whence == 0 {
        rewound(fd);
    }
    // SAFETY: аргументы передаются без изменений.
    unsafe { syscall3(SYS_LSEEK, fd.into(), offset, whence.into()) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lseek64(fd: c_int, offset: c_long, whence: c_int) -> c_long {
    // SAFETY: на AArch64 это та же функция.
    unsafe { lseek(fd, offset, whence) }
}
