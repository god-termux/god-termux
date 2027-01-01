//! Вызовы в glibc для x86_64: `mov eax, номер` незадолго до `syscall`.
const ROBUST_LIST: u32 = 273;
const RSEQ: u32 = 334;
const CLONE3: u32 = 435;
const CLOSE_RANGE: u32 = 436;
const SYSCALL: [u8; 2] = [0x0f, 0x05];
const CDQE: [u8; 2] = [0x48, 0x98]; // расширяет eax со знаком до rax
const ENOSYS: i32 = -38;
const BACK: usize = 64;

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

pub fn patch(code: &mut [u8], _is_libc: bool, found: &mut Found) -> bool {
    let mut last = 0;
    for j in 0..code.len().saturating_sub(1) {
        if code[j..j + 2] != SYSCALL {
            continue;
        }
        let from = last.max(j.saturating_sub(BACK));
        last = j + 2;
        // mov eax, imm32
        let place = (from..j.saturating_sub(4)).rev().find(|&at| {
            code[at] == 0xb8 && matches!(u32::from_le_bytes([code[at + 1], code[at + 2], code[at + 3], code[at + 4]]), ROBUST_LIST | RSEQ | CLONE3 | CLOSE_RANGE)
        });
        if let Some(at) = place {
            found.take(u32::from_le_bytes([code[at + 1], code[at + 2], code[at + 3], code[at + 4]]));
            code[at + 1..at + 5].copy_from_slice(&ENOSYS.to_le_bytes());
            code[j..j + 2].copy_from_slice(&CDQE);
        }
    }
    true
}
