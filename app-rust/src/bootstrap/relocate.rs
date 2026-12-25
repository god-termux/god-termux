//! Patch only the byte ranges indexed at packaging time, after verifying the source hash.
use crate::i18n::tr;
use super::{digest, invalid, io, Entry, SHIM};
use crate::paths::{DEFAULT_PACKAGE, TEMPLATE};
use md5::{Digest, Md5};
use std::collections::HashMap;

pub(super) struct Relocation<'a> {
    marker: &'a str,
    package: &'a str,
    elf_slot: Vec<u8>,
    dpkg_root: String,
    md5: HashMap<String, String>,
    shim: HashMap<String, String>,
}

impl<'a> Relocation<'a> {
    pub fn new(version: u32, marker: &'a str, package: &'a str) -> io::Result<Self> {
        // Old archives include the literal application ID in a nested DEX.
        if !((matches!(version, 2 | 3) && marker == DEFAULT_PACKAGE && package == marker)
            || (version == 3 && marker == TEMPLATE && package.len() <= marker.len()))
        {
            return Err(invalid(
                tr("Для этого ID нужен переносимый bootstrap с подходящей длиной имени", "This app ID needs a relocatable bootstrap with a matching name length"),
            ));
        }
        let mut elf_slot = package.as_bytes().to_vec();
        // Linux treats consecutive directory separators as one. Keep every ELF
        // offset, including suffix references and strlen constants, unchanged.
        elf_slot.resize(marker.len(), b'/');
        Ok(Self {
            marker,
            package,
            elf_slot,
            dpkg_root: format!("data/data/{package}/files/usr/"),
            md5: HashMap::new(),
            shim: HashMap::new(),
        })
    }

    pub fn link(&self, name: &str) -> String {
        name.replace(self.marker, self.package)
    }

    fn patch(&self, buf: &mut Vec<u8>, offsets: &[usize]) -> io::Result<()> {
        let elf = buf.starts_with(b"\x7fELF");
        if !elf && buf.contains(&0) {
            return Err(invalid(tr("Неизвестный формат двоичного файла", "Unknown binary file format")));
        }
        let marker = self.marker.as_bytes();
        let mut read = 0;
        let mut write = 0;
        for &pos in offsets {
            if pos < read || buf.get(pos..).is_none_or(|s| !s.starts_with(marker)) {
                return Err(invalid(tr("Неверное смещение имени пакета", "Invalid package name offset")));
            }
            let end = pos + marker.len();
            if elf {
                if pos == 0 || buf[pos - 1] != b'/' || !matches!(buf.get(end), Some(b'/' | 0)) {
                    return Err(invalid(tr("Ожидался компонент пути ELF", "Expected an ELF path component")));
                }
                buf[pos..end].copy_from_slice(&self.elf_slot);
            } else {
                buf.copy_within(read..pos, write);
                write += pos - read;
                buf[write..write + self.package.len()].copy_from_slice(self.package.as_bytes());
                write += self.package.len();
            }
            read = end;
        }
        if !elf {
            buf.copy_within(read.., write);
            buf.truncate(write + buf.len() - read);
        }
        Ok(())
    }

    pub fn adapt(&mut self, entry: &Entry, buf: &mut Vec<u8>, runtime: bool) -> io::Result<()> {
        if self.marker == self.package {
            return Ok(());
        }
        let name = entry.path.as_str();
        let changed = !entry.offsets.is_empty();
        if changed {
            self.patch(buf, &entry.offsets)?;
        }
        if runtime {
            if name == "libexec/god-fhs/SHA256SUMS" {
                update_sums(buf, 64, "", &self.shim)?;
            } else if let Some(file) = name.strip_prefix(SHIM).and_then(|s| s.strip_prefix('/')) {
                if changed {
                    self.shim.insert(file.into(), digest(buf));
                }
            }
        } else if name.starts_with("var/lib/dpkg/info/") && name.ends_with(".md5sums") {
            update_sums(buf, 32, &self.dpkg_root, &self.md5)?;
        } else if changed {
            // dpkg's inventory format uses MD5. Asset integrity uses SHA-256 above.
            self.md5
                .insert(name.into(), format!("{:x}", Md5::digest(buf)));
        }
        Ok(())
    }
}

fn update_sums(
    buf: &mut [u8],
    width: usize,
    root: &str,
    sums: &HashMap<String, String>,
) -> io::Result<()> {
    for line in buf
        .split_mut(|c| *c == b'\n')
        .filter(|line| !line.is_empty())
    {
        if line.get(width..width + 2) != Some(b"  ") {
            return Err(invalid(tr("Некорректный список контрольных сумм", "Invalid checksum list")));
        }
        let file = std::str::from_utf8(&line[width + 2..])
            .map_err(|_| invalid(tr("Некорректное имя файла", "Invalid file name")))?;
        if let Some(sum) = file.strip_prefix(root).and_then(|f| sums.get(f)) {
            line[..width].copy_from_slice(sum.as_bytes());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_width_only_for_elf() {
        for package in [
            "a.b",
            "org.example.terminal",
            "org.example.abcdefghijklmnopqrst",
        ] {
            let r = Relocation::new(3, TEMPLATE, package).unwrap();
            let template = format!("/data/data/{TEMPLATE}/files/usr/bin/bash");
            let mut text = format!("{template}\n{template}").into_bytes();
            r.patch(&mut text, &[11, 12 + template.len()]).unwrap();
            assert_eq!(
                String::from_utf8(text).unwrap(),
                format!("{template}\n{template}").replace(TEMPLATE, package)
            );
            let mut elf = format!("\x7fELF{template}\0tail").into_bytes();
            let original = elf.len();
            r.patch(&mut elf, &[15]).unwrap();
            assert_eq!(elf.len(), original);
            assert!(elf.ends_with(b"/bin/bash\0tail"));
            let path = std::str::from_utf8(&elf[4..original - 5]).unwrap();
            assert_eq!(
                std::path::Path::new(path),
                std::path::Path::new(&template.replace(TEMPLATE, package))
            );
        }
    }

    #[test]
    fn rejects_unsupported_archives_and_offsets() {
        assert!(Relocation::new(3, DEFAULT_PACKAGE, "org.example.terminal").is_err());
        assert!(Relocation::new(3, TEMPLATE, &"x".repeat(33)).is_err());
        let r = Relocation::new(3, TEMPLATE, "a.b").unwrap();
        assert!(r
            .patch(&mut TEMPLATE.as_bytes().to_vec(), &[usize::MAX])
            .is_err());
        assert!(r.patch(&mut TEMPLATE.as_bytes().to_vec(), &[0, 0]).is_err());
        assert!(r
            .patch(&mut format!("\x7fELF{TEMPLATE}\0").into_bytes(), &[4])
            .is_err());
    }
}
