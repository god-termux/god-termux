//! Вызовы в glibc для 32-битного ARM: номер лежит в r7 незадолго до `svc #0`.
const ROBUST_LIST: u32 = 338;
const RSEQ: u32 = 398;
const CLONE3: u32 = 435;
const CLOSE_RANGE: u32 = 436;
const SVC: u32 = 0xef00_0000;
const NO_SYSCALL: u32 = 0xe3e0_0025; // mvn r0, #37
/// Самое большое расстояние в glibc 2.43 — 10 команд.
const BACK: usize = 12;

/// Без первых двух вызовов glibc не запустить, поэтому их отсутствие значит, что она незнакомая.
#[derive(Default)]
pub struct Found {
    robust_list: bool,
    rseq: bool,
}

impl Found {
    pub fn complete(&self, _is_libc: bool) -> bool {
        self.robust_list && self.rseq
    }

    fn take(&mut self, nr: u32) -> bool {
        match nr {
            ROBUST_LIST => self.robust_list = true,
            RSEQ => self.rseq = true,
            CLONE3 | CLOSE_RANGE => {}
            _ => return false,
        }
        true
    }
}

/// Число, которое команда кладёт в r7.
fn number(words: &[u32], at: usize) -> Option<u32> {
    let word = words[at];
    match word & 0xffff_f000 {
        0xe3a0_7000 => Some((word & 0xff).rotate_right((word >> 8 & 15) * 2)), // mov r7, #n
        0xe59f_7000 => words.get(at + 2 + (word & 0xfff) as usize / 4).copied(), // ldr r7, [pc, #n]
        _ if word & 0xfff0_f000 == 0xe300_7000 => Some(word >> 4 & 0xf000 | word & 0xfff), // movw r7, #n
        _ => None,
    }
}

pub fn patch(code: &mut [u8], _is_libc: bool, found: &mut Found) -> bool {
    // SAFETY: у `u32` нет запрещённых значений, неровные края остаются за пределами среза.
    let (_, words, _) = unsafe { code.align_to_mut::<u32>() };
    for j in 0..words.len() {
        if words[j] == SVC
            && let Some(nr) = (j.saturating_sub(BACK)..j).rev().find_map(|at| number(words, at))
            && found.take(nr)
        {
            words[j] = NO_SYSCALL;
        }
    }
    true
}
