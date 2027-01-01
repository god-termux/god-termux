//! Вызовы в glibc для arm64: по образцам команд перед `svc #0`.
struct Site {
    libc: bool,
    count: usize,
    insn: [u32; 7],
}

const SITES: [Site; 6] = [
    Site {
        libc: false,
        count: 7,
        insn: [
            0xd2800c68, 0xf9007681, 0x39400000, 0xd2800301, 0x39104680, 0xd1190260, 0xa90d8280,
        ],
    }, // ld.so: robust
    Site {
        libc: false,
        count: 3,
        insn: [0xd2978003, 0xd28024a8, 0xf2ba8503, 0, 0, 0, 0],
    }, // ld.so: rseq
    Site {
        libc: true,
        count: 3,
        insn: [0xd2800301, 0xd2800c68, 0xa90d80c0, 0, 0, 0, 0],
    }, // _Fork: robust
    Site {
        libc: true,
        count: 4,
        insn: [0xd2800301, 0xd2800c68, 0xf9400000, 0x91038000, 0, 0, 0],
    }, // pthread: robust
    Site {
        libc: true,
        count: 4,
        insn: [0xf2ba8503, 0xd28024a8, 0xb9000480, 0xaa0403e0, 0, 0, 0],
    }, // pthread: rseq
    // Старый Android убивает за clone3, а glibc зовёт его при заблокированных сигналах. С ENOSYS она берёт clone.
    Site {
        libc: true,
        count: 2,
        insn: [0xaa0a03e0, 0xd2803668, 0, 0, 0, 0, 0],
    }, // clone3
];
/// В старых glibc для arm64 этого вызова нет, его отсутствие не ошибка.
const CLONE3: usize = 5;
/// `mov x8, #436`. `posix_spawn` зовёт `close_range`, когда сигналы заблокированы, а обработчики сняты, и старый
/// Android убивает дочерний процесс (так запускает программы Python 3.14). С ENOSYS glibc закрывает файлы по списку.
const CLOSE_RANGE: u32 = 0xd280_3688;
const NO_SYSCALL: u32 = 0x9280_04a0; // mov x0, #-ENOSYS

pub struct Found([bool; SITES.len()]);

impl Default for Found {
    fn default() -> Self {
        Found([false; SITES.len()])
    }
}

impl Found {
    pub fn complete(&self, is_libc: bool) -> bool {
        SITES.iter().enumerate().all(|(k, site)| site.libc != is_libc || self.0[k] || k == CLONE3)
    }
}

/// Правит исполняемый кусок. `false` — образец встретился дважды, такую glibc трогать нельзя.
pub fn patch(code: &mut [u8], is_libc: bool, found: &mut Found) -> bool {
    // SAFETY: у `u32` нет запрещённых значений, неровные края остаются за пределами среза.
    let (_, words, _) = unsafe { code.align_to_mut::<u32>() };
    for j in 3..words.len() {
        if words[j] != 0xd400_0001 {
            continue; // svc #0
        }
        if is_libc && (1..=3).any(|back| words[j - back] == CLOSE_RANGE) {
            words[j] = NO_SYSCALL;
            continue;
        }
        for (k, site) in SITES.iter().enumerate() {
            let n = site.count;
            if site.libc != is_libc || j < n {
                continue;
            }
            let fits = (0..n).all(|m| {
                let word = words[j - n + m];
                (if k == 0 && m == 2 { word & 0xffc0_03ff } else { word }) == site.insn[m]
            });
            if !fits {
                continue;
            }
            if core::mem::replace(&mut found.0[k], true) {
                return false;
            }
            words[j] = NO_SYSCALL;
            break;
        }
    }
    true
}
