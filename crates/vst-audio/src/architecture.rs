//! Bounded binary-header inspection; plugin code is never loaded here.
use crate::{PluginFormat, StartError, StartErrorKind};
use std::{fs::File, io::Read, path::Path};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Architecture {
    X86,
    X86_64,
    Aarch64,
}

/// The binary runtime a plugin needs, beyond its CPU architecture.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum PluginRuntime {
    /// Built for this OS's own runtime (bionic on Android, the platform's normal ABI elsewhere).
    Native,
    /// A glibc Linux ELF on a non-glibc host (Android).
    LinuxGlibc,
    /// A Windows PE binary on a non-Windows host.
    Windows,
}

impl Architecture {
    /// The architecture this process was built for.
    pub fn host() -> Self {
        #[cfg(target_arch = "x86")]
        {
            Self::X86
        }
        #[cfg(target_arch = "x86_64")]
        {
            Self::X86_64
        }
        #[cfg(target_arch = "aarch64")]
        {
            Self::Aarch64
        }
    }

    /// Whether this architecture can run on the host platform. Optional OS
    /// support (multilib, Windows emulation or Rosetta) must also be installed.
    pub fn runs_on_host(self) -> bool {
        self == Self::host()
            || matches!((Self::host(), self), (Self::X86_64, Self::X86))
                && cfg!(any(target_os = "windows", target_os = "linux"))
            || matches!((Self::host(), self), (Self::Aarch64, Self::X86_64))
                && cfg!(any(target_os = "windows", target_os = "macos"))
            || matches!((Self::host(), self), (Self::Aarch64, Self::X86))
                && cfg!(target_os = "windows")
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::X86 => "x86",
            Self::X86_64 => "x86_64",
            Self::Aarch64 => "aarch64",
        }
    }
}

/// The architectures a plugin binary is built for, including universal Mach-O
/// slices and every binary present in this OS's VST3 bundle folders.
/// Reads at most the first 4096 bytes of each binary, without loading it.
pub fn plugin_architectures(
    path: &Path,
    format: PluginFormat,
) -> Result<Vec<Architecture>, StartError> {
    if !path.is_dir() {
        return read_binary(path);
    }
    let name = path.file_name().ok_or_else(invalid)?;
    let mut architectures = Vec::new();
    if format == PluginFormat::Vst3 {
        #[cfg(target_os = "macos")]
        if let Some(binary) = macos_executable(path) {
            return read_binary(&binary);
        }
        for candidate in vst3_binary_candidates(path, name) {
            if candidate.is_file() {
                for architecture in read_binary(&candidate)? {
                    insert(&mut architectures, architecture);
                }
            }
        }
    } else {
        #[cfg(target_os = "macos")]
        if path.extension().is_some_and(|extension| extension == "vst")
            && let Some(binary) = macos_executable(path)
        {
            return read_binary(&binary);
        }
    }
    #[cfg(target_os = "macos")]
    if let Some(binary) = macos_executable(path) {
        for architecture in read_binary(&binary)? {
            insert(&mut architectures, architecture);
        }
    }
    if architectures.is_empty() {
        return Err(StartError::new(
            StartErrorKind::Start,
            "plugin bundle has no binary for this platform",
        ));
    }
    Ok(architectures)
}

fn vst3_binary_candidates(bundle: &Path, name: &std::ffi::OsStr) -> Vec<std::path::PathBuf> {
    #[cfg(target_os = "windows")]
    {
        [
            "x86-win",
            "x86_64-win",
            "arm64-win",
            "arm64ec-win",
            "arm64x-win",
        ]
        .into_iter()
        .map(|folder| bundle.join("Contents").join(folder).join(name))
        .collect()
    }
    #[cfg(not(target_os = "windows"))]
    {
        let native = native_vst3_candidates(bundle, name);
        if native.iter().any(|binary| binary.is_file()) {
            native
        } else {
            windows_vst3_candidates(bundle, name)
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn windows_vst3_candidates(bundle: &Path, name: &std::ffi::OsStr) -> Vec<std::path::PathBuf> {
    ["x86-win", "x86_64-win", "arm64-win"]
        .into_iter()
        .map(|folder| bundle.join("Contents").join(folder).join(name))
        .collect()
}

#[cfg(target_os = "linux")]
fn native_vst3_candidates(bundle: &Path, name: &std::ffi::OsStr) -> Vec<std::path::PathBuf> {
    ["i386-linux", "x86_64-linux", "aarch64-linux"]
        .into_iter()
        .map(|folder| {
            bundle
                .join("Contents")
                .join(folder)
                .join(Path::new(name).with_extension("so"))
        })
        .collect()
}

#[cfg(all(target_os = "android", target_arch = "aarch64"))]
fn native_vst3_candidates(bundle: &Path, name: &std::ffi::OsStr) -> Vec<std::path::PathBuf> {
    ["aarch64-android", "aarch64-linux"]
        .into_iter()
        .map(|folder| {
            bundle
                .join("Contents")
                .join(folder)
                .join(Path::new(name).with_extension("so"))
        })
        .collect()
}

#[cfg(all(target_os = "android", target_arch = "x86_64"))]
fn native_vst3_candidates(bundle: &Path, name: &std::ffi::OsStr) -> Vec<std::path::PathBuf> {
    ["x86_64-android", "x86_64-linux"]
        .into_iter()
        .map(|folder| {
            bundle
                .join("Contents")
                .join(folder)
                .join(Path::new(name).with_extension("so"))
        })
        .collect()
}

#[cfg(target_os = "macos")]
fn native_vst3_candidates(bundle: &Path, name: &std::ffi::OsStr) -> Vec<std::path::PathBuf> {
    vec![
        bundle
            .join("Contents/MacOS")
            .join(Path::new(name).with_extension("")),
    ]
}

/// Inspects bounded binary headers without loading the plugin.
#[cfg(target_os = "windows")]
pub fn plugin_runtime(_path: &Path, _format: PluginFormat) -> Result<PluginRuntime, StartError> {
    Ok(PluginRuntime::Native)
}

/// Inspects bounded binary headers without loading the plugin.
#[cfg(not(target_os = "windows"))]
pub fn plugin_runtime(path: &Path, format: PluginFormat) -> Result<PluginRuntime, StartError> {
    if !path.is_dir() {
        if format == PluginFormat::Vst2
            && path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("dll"))
            && is_pe(path)?
        {
            return Ok(PluginRuntime::Windows);
        }
        #[cfg(target_os = "android")]
        return android_elf_runtime(path);
        #[cfg(not(target_os = "android"))]
        return Ok(PluginRuntime::Native);
    }
    if format != PluginFormat::Vst3 {
        return Ok(PluginRuntime::Native);
    }
    let name = path.file_name().ok_or_else(invalid)?;
    let native = native_vst3_candidates(path, name);
    #[cfg(target_os = "android")]
    {
        let mut glibc = false;
        for binary in native.iter().filter(|binary| binary.is_file()) {
            match android_elf_runtime(binary)? {
                PluginRuntime::Native => return Ok(PluginRuntime::Native),
                PluginRuntime::LinuxGlibc => glibc = true,
                PluginRuntime::Windows => unreachable!(),
            }
        }
        if glibc {
            return Ok(PluginRuntime::LinuxGlibc);
        }
    }
    #[cfg(target_os = "linux")]
    if native.iter().any(|binary| binary.is_file()) {
        return Ok(PluginRuntime::Native);
    }
    #[cfg(target_os = "macos")]
    if native.iter().any(|binary| binary.is_file()) || macos_executable(path).is_some() {
        return Ok(PluginRuntime::Native);
    }
    let windows = windows_vst3_candidates(path, name);
    let mut found = false;
    for binary in windows.iter().filter(|binary| binary.is_file()) {
        found = true;
        if !is_pe(binary)? {
            return Err(invalid());
        }
    }
    if found {
        Ok(PluginRuntime::Windows)
    } else {
        Err(StartError::new(
            StartErrorKind::Start,
            "plugin bundle has no binary for this platform",
        ))
    }
}

#[cfg(not(target_os = "windows"))]
fn is_pe(path: &Path) -> Result<bool, StartError> {
    let header = read_header(path)?;
    if header.get(..2) != Some(b"MZ") {
        return Ok(false);
    }
    parse(&header)?;
    Ok(true)
}

/// A macOS bundle's executable: `Contents/MacOS/<bundle name>`, or the only
/// file there when the executable is named otherwise (`CFBundleExecutable`).
#[cfg(target_os = "macos")]
fn macos_executable(bundle: &Path) -> Option<std::path::PathBuf> {
    let folder = bundle.join("Contents/MacOS");
    let named = folder.join(Path::new(bundle.file_name()?).with_extension(""));
    if named.is_file() {
        return Some(named);
    }
    let mut files = std::fs::read_dir(&folder)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_file());
    let only = files.next()?;
    files.next().is_none().then_some(only)
}

fn invalid() -> StartError {
    StartError::new(
        StartErrorKind::InvalidInput,
        "unsupported or truncated plugin binary header",
    )
}

fn insert(architectures: &mut Vec<Architecture>, architecture: Architecture) {
    if !architectures.contains(&architecture) {
        architectures.push(architecture);
    }
}

#[cfg(target_os = "android")]
#[derive(Clone, Copy)]
struct ElfSegment {
    kind: u32,
    offset: u64,
    virtual_address: u64,
    file_size: u64,
}

#[cfg(target_os = "android")]
fn elf_u16(data: &[u8], offset: usize) -> Result<u16, StartError> {
    Ok(u16::from_le_bytes(bytes::<2>(data, offset)?))
}

#[cfg(target_os = "android")]
fn elf_u32(data: &[u8], offset: usize) -> Result<u32, StartError> {
    Ok(u32::from_le_bytes(bytes::<4>(data, offset)?))
}

#[cfg(target_os = "android")]
fn elf_u64(data: &[u8], offset: usize) -> Result<u64, StartError> {
    Ok(u64::from_le_bytes(bytes::<8>(data, offset)?))
}

#[cfg(target_os = "android")]
fn file_bytes(path: &Path, offset: u64, length: usize) -> Result<Vec<u8>, StartError> {
    const MAX_INSPECTED_OFFSET: u64 = 64 * 1024 * 1024;
    let end = offset.checked_add(length as u64).ok_or_else(invalid)?;
    if end > MAX_INSPECTED_OFFSET {
        return Err(invalid());
    }
    let mut file = File::open(path).map_err(|e| {
        StartError::new(
            StartErrorKind::Io,
            format!("open Android ELF {}: {e}", path.display()),
        )
    })?;
    let mut remaining = offset;
    let mut scratch = [0u8; 8192];
    while remaining != 0 {
        let count = file
            .read(&mut scratch[..usize::try_from(remaining.min(8192)).unwrap()])
            .map_err(|e| {
                StartError::new(
                    StartErrorKind::Io,
                    format!(
                        "read Android ELF {} at offset {}: {e}",
                        path.display(),
                        offset - remaining
                    ),
                )
            })?;
        if count == 0 {
            return Err(invalid());
        }
        remaining -= count as u64;
    }
    let mut result = vec![0; length];
    if let Err(error) = file.read_exact(&mut result) {
        if error.kind() == std::io::ErrorKind::UnexpectedEof {
            return Err(invalid());
        }
        return Err(StartError::new(
            StartErrorKind::Io,
            format!(
                "read Android ELF {} at offset {offset}: {error}",
                path.display()
            ),
        ));
    }
    Ok(result)
}

#[cfg(target_os = "android")]
fn android_elf_runtime(path: &Path) -> Result<PluginRuntime, StartError> {
    const PT_LOAD: u32 = 1;
    const PT_DYNAMIC: u32 = 2;
    const PT_INTERP: u32 = 3;
    const DT_NULL: u64 = 0;
    const DT_NEEDED: u64 = 1;
    const DT_STRTAB: u64 = 5;
    const DT_STRSZ: u64 = 10;

    let header = file_bytes(path, 0, 64)?;
    if header.get(..4) != Some(b"\x7fELF") {
        return Ok(PluginRuntime::Native);
    }
    if header.get(5) != Some(&1) {
        return Err(invalid());
    }
    let class = *header.get(4).ok_or_else(invalid)?;
    let (program_offset, entry_size, count) = match class {
        1 => (
            u64::from(elf_u32(&header, 28)?),
            usize::from(elf_u16(&header, 42)?),
            usize::from(elf_u16(&header, 44)?),
        ),
        2 => (
            elf_u64(&header, 32)?,
            usize::from(elf_u16(&header, 54)?),
            usize::from(elf_u16(&header, 56)?),
        ),
        _ => return Err(invalid()),
    };
    let minimum_entry = if class == 1 { 32 } else { 56 };
    if count > 256 || (count != 0 && entry_size < minimum_entry) {
        return Err(invalid());
    }
    let table_size = entry_size.checked_mul(count).ok_or_else(invalid)?;
    let table = file_bytes(path, program_offset, table_size)?;
    let mut segments = Vec::with_capacity(count);
    for index in 0..count {
        let entry = &table[index * entry_size..(index + 1) * entry_size];
        let segment = if class == 1 {
            ElfSegment {
                kind: elf_u32(entry, 0)?,
                offset: u64::from(elf_u32(entry, 4)?),
                virtual_address: u64::from(elf_u32(entry, 8)?),
                file_size: u64::from(elf_u32(entry, 16)?),
            }
        } else {
            ElfSegment {
                kind: elf_u32(entry, 0)?,
                offset: elf_u64(entry, 8)?,
                virtual_address: elf_u64(entry, 16)?,
                file_size: elf_u64(entry, 32)?,
            }
        };
        segments.push(segment);
    }
    for segment in segments.iter().filter(|segment| segment.kind == PT_INTERP) {
        let length = usize::try_from(segment.file_size.min(512)).map_err(|_| invalid())?;
        let interpreter = file_bytes(path, segment.offset, length)?;
        if interpreter
            .windows(b"ld-linux".len())
            .any(|part| part == b"ld-linux")
        {
            return Ok(PluginRuntime::LinuxGlibc);
        }
    }
    let Some(dynamic) = segments.iter().find(|segment| segment.kind == PT_DYNAMIC) else {
        return Ok(PluginRuntime::Native);
    };
    let dynamic_entry_size = if class == 1 { 8 } else { 16 };
    let dynamic_size =
        usize::try_from(dynamic.file_size.min(1024 * 1024)).map_err(|_| invalid())?;
    if dynamic.file_size > 1024 * 1024 || dynamic_size % dynamic_entry_size != 0 {
        return Err(invalid());
    }
    let entries = file_bytes(path, dynamic.offset, dynamic_size)?;
    let mut string_address = None;
    let mut string_size = None;
    let mut needed = Vec::new();
    for entry in entries.chunks_exact(dynamic_entry_size) {
        let (tag, value) = if class == 1 {
            (u64::from(elf_u32(entry, 0)?), u64::from(elf_u32(entry, 4)?))
        } else {
            (elf_u64(entry, 0)?, elf_u64(entry, 8)?)
        };
        match tag {
            DT_NULL => break,
            DT_NEEDED => needed.push(value),
            DT_STRTAB => string_address = Some(value),
            DT_STRSZ => string_size = Some(value),
            _ => {}
        }
    }
    if needed.is_empty() {
        return Ok(PluginRuntime::Native);
    }
    let string_address = string_address.ok_or_else(invalid)?;
    let string_size = string_size
        .filter(|size| *size <= 16 * 1024 * 1024)
        .ok_or_else(invalid)?;
    let load = segments
        .iter()
        .filter(|segment| segment.kind == PT_LOAD)
        .find(|segment| {
            string_address >= segment.virtual_address
                && string_address - segment.virtual_address < segment.file_size
        })
        .ok_or_else(invalid)?;
    let string_offset = load
        .offset
        .checked_add(string_address - load.virtual_address)
        .ok_or_else(invalid)?;
    for needed_offset in needed {
        if needed_offset >= string_size {
            return Err(invalid());
        }
        let available =
            usize::try_from((string_size - needed_offset).min(512)).map_err(|_| invalid())?;
        let name = file_bytes(path, string_offset + needed_offset, available)?;
        let name = &name[..name
            .iter()
            .position(|byte| *byte == 0)
            .ok_or_else(invalid)?];
        if name == b"libc.so.6" {
            return Ok(PluginRuntime::LinuxGlibc);
        }
    }
    Ok(PluginRuntime::Native)
}

fn read_header(path: &Path) -> Result<Vec<u8>, StartError> {
    let mut file =
        File::open(path).map_err(|e| StartError::new(StartErrorKind::Io, e.to_string()))?;
    let mut header = vec![0u8; 4096];
    let mut length = 0;
    while length < header.len() {
        match file.read(&mut header[length..]) {
            Ok(0) => break,
            Ok(count) => length += count,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(StartError::new(StartErrorKind::Io, e.to_string())),
        }
    }
    header.truncate(length);
    Ok(header)
}

fn read_binary(path: &Path) -> Result<Vec<Architecture>, StartError> {
    parse(&read_header(path)?)
}

fn bytes<const N: usize>(header: &[u8], offset: usize) -> Result<[u8; N], StartError> {
    header
        .get(offset..offset.checked_add(N).ok_or_else(invalid)?)
        .and_then(|part| part.try_into().ok())
        .ok_or_else(invalid)
}

fn mach_cpu(cpu: u32) -> Result<Architecture, StartError> {
    match cpu {
        7 => Ok(Architecture::X86),
        0x01000007 => Ok(Architecture::X86_64),
        0x0100000c => Ok(Architecture::Aarch64),
        _ => Err(invalid()),
    }
}

fn parse(header: &[u8]) -> Result<Vec<Architecture>, StartError> {
    let magic = bytes::<4>(header, 0)?;
    let architecture = if magic[..2] == *b"MZ" {
        let offset =
            usize::try_from(u32::from_le_bytes(bytes(header, 0x3c)?)).map_err(|_| invalid())?;
        if bytes::<4>(header, offset)? != *b"PE\0\0" {
            return Err(invalid());
        }
        match u16::from_le_bytes(bytes(header, offset.checked_add(4).ok_or_else(invalid)?)?) {
            0x014c => Architecture::X86,
            0x8664 => Architecture::X86_64,
            0xaa64 => Architecture::Aarch64,
            _ => return Err(invalid()),
        }
    } else if magic == *b"\x7fELF" {
        if header.get(5) != Some(&1) {
            return Err(invalid());
        }
        match u16::from_le_bytes(bytes(header, 18)?) {
            3 => Architecture::X86,
            62 => Architecture::X86_64,
            183 => Architecture::Aarch64,
            _ => return Err(invalid()),
        }
    } else {
        match u32::from_le_bytes(magic) {
            0xfeedface | 0xfeedfacf => {
                let architecture = mach_cpu(u32::from_le_bytes(bytes(header, 4)?))?;
                if (u32::from_le_bytes(magic) == 0xfeedface) != (architecture == Architecture::X86)
                {
                    return Err(invalid());
                }
                architecture
            }
            _ => {
                let entry_size = match u32::from_be_bytes(magic) {
                    0xcafebabe => 20,
                    0xcafebabf => 32,
                    _ => return Err(invalid()),
                };
                let count = u32::from_be_bytes(bytes(header, 4)?);
                if !(1..=32).contains(&count) {
                    return Err(invalid());
                }
                let count = count as usize;
                // Validate the whole bounded table, not just each entry's CPU field.
                if header.len() < 8 + count * entry_size {
                    return Err(invalid());
                }
                let mut architectures = Vec::new();
                for index in 0..count {
                    insert(
                        &mut architectures,
                        mach_cpu(u32::from_be_bytes(bytes(header, 8 + index * entry_size)?))?,
                    );
                }
                return Ok(architectures);
            }
        }
    };
    Ok(vec![architecture])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };

    pub(crate) struct Directory(PathBuf);
    impl Directory {
        pub(crate) fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "vst-audio-arch-{}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
        pub(crate) fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    pub(crate) fn elf(architecture: Architecture) -> Vec<u8> {
        let mut header = vec![0; 64];
        header[..4].copy_from_slice(b"\x7fELF");
        header[4] = if architecture == Architecture::X86 {
            1
        } else {
            2
        };
        header[5] = 1;
        let machine: u16 = match architecture {
            Architecture::X86 => 3,
            Architecture::X86_64 => 62,
            Architecture::Aarch64 => 183,
        };
        header[18..20].copy_from_slice(&machine.to_le_bytes());
        header
    }

    #[cfg(not(target_os = "windows"))]
    fn pe(architecture: Architecture) -> Vec<u8> {
        let mut header = vec![0; 128];
        header[..2].copy_from_slice(b"MZ");
        header[0x3c..0x40].copy_from_slice(&64u32.to_le_bytes());
        header[64..68].copy_from_slice(b"PE\0\0");
        let machine: u16 = match architecture {
            Architecture::X86 => 0x014c,
            Architecture::X86_64 => 0x8664,
            Architecture::Aarch64 => 0xaa64,
        };
        header[68..70].copy_from_slice(&machine.to_le_bytes());
        header
    }

    #[cfg(target_os = "android")]
    fn dynamic_elf(needed: &[u8]) -> Vec<u8> {
        const PROGRAMS: usize = 64;
        const DYNAMIC: usize = PROGRAMS + 2 * 56;
        const STRINGS: usize = DYNAMIC + 4 * 16;
        let mut image = vec![0; STRINGS + needed.len() + 1];
        image[..4].copy_from_slice(b"\x7fELF");
        image[4] = 2;
        image[5] = 1;
        image[18..20].copy_from_slice(&183u16.to_le_bytes());
        image[32..40].copy_from_slice(&(PROGRAMS as u64).to_le_bytes());
        image[54..56].copy_from_slice(&56u16.to_le_bytes());
        image[56..58].copy_from_slice(&2u16.to_le_bytes());
        image[PROGRAMS..PROGRAMS + 4].copy_from_slice(&1u32.to_le_bytes());
        image[PROGRAMS + 16..PROGRAMS + 24].copy_from_slice(&0x1000u64.to_le_bytes());
        let image_length = image.len() as u64;
        image[PROGRAMS + 32..PROGRAMS + 40].copy_from_slice(&image_length.to_le_bytes());
        let dynamic_program = PROGRAMS + 56;
        image[dynamic_program..dynamic_program + 4].copy_from_slice(&2u32.to_le_bytes());
        image[dynamic_program + 8..dynamic_program + 16]
            .copy_from_slice(&(DYNAMIC as u64).to_le_bytes());
        image[dynamic_program + 16..dynamic_program + 24]
            .copy_from_slice(&(0x1000 + DYNAMIC as u64).to_le_bytes());
        image[dynamic_program + 32..dynamic_program + 40]
            .copy_from_slice(&(4 * 16u64).to_le_bytes());
        for (index, (tag, value)) in [
            (5u64, 0x1000 + STRINGS as u64),
            (10, needed.len() as u64 + 1),
            (1, 0),
            (0, 0),
        ]
        .into_iter()
        .enumerate()
        {
            let offset = DYNAMIC + index * 16;
            image[offset..offset + 8].copy_from_slice(&tag.to_le_bytes());
            image[offset + 8..offset + 16].copy_from_slice(&value.to_le_bytes());
        }
        image[STRINGS..STRINGS + needed.len()].copy_from_slice(needed);
        image
    }

    fn fat(magic: u32, cpus: &[u32]) -> Vec<u8> {
        let size = if magic == 0xcafebabe { 20 } else { 32 };
        let mut header = vec![0; 8 + cpus.len() * size];
        header[..4].copy_from_slice(&magic.to_be_bytes());
        header[4..8].copy_from_slice(&(cpus.len() as u32).to_be_bytes());
        for (index, cpu) in cpus.iter().enumerate() {
            header[8 + index * size..12 + index * size].copy_from_slice(&cpu.to_be_bytes());
        }
        header
    }

    #[test]
    fn worker_selection_and_registration() {
        use crate::{Host, PluginDescriptor};
        let directory = Directory::new();
        let path = directory.path().join("plugin");
        let plugin = PluginDescriptor::new(&path, PluginFormat::Vst2);
        let host = Host::new("native");
        assert_eq!(host.worker_for(&plugin).unwrap(), Path::new("native"));
        fs::write(&path, b"unreadable header").unwrap();
        assert_eq!(host.worker_for(&plugin).unwrap(), Path::new("native"));
        for architecture in [
            Architecture::X86,
            Architecture::X86_64,
            Architecture::Aarch64,
        ] {
            fs::write(&path, elf(architecture)).unwrap();
            if architecture == Architecture::host() {
                assert_eq!(host.worker_for(&plugin).unwrap(), Path::new("native"));
                assert_eq!(
                    host.clone()
                        .with_worker(architecture, "replacement")
                        .worker_for(&plugin)
                        .unwrap(),
                    Path::new("replacement")
                );
            } else {
                let error = host.worker_for(&plugin).unwrap_err();
                assert!(error.to_string().contains(architecture.name()));
                let registered = host
                    .clone()
                    .with_worker(architecture, "old")
                    .with_worker(architecture, "foreign");
                if architecture.runs_on_host() {
                    assert_eq!(
                        registered.worker_for(&plugin).unwrap(),
                        Path::new("foreign")
                    );
                } else {
                    assert!(registered.worker_for(&plugin).is_err());
                }
            }
        }
        // A universal binary always prefers the native worker, irrespective of
        // slice or registration order.
        fs::write(&path, fat(0xcafebabe, &[7, 0x01000007, 0x0100000c])).unwrap();
        let host = host
            .with_worker(Architecture::X86, "x86")
            .with_worker(Architecture::X86_64, "x64")
            .with_worker(Architecture::Aarch64, "arm");
        assert_eq!(host.worker_for(&plugin).unwrap(), host.worker_path());
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn windows_runtime_detection_and_selection_ignore_host_cpu_compatibility() {
        use crate::{Host, PluginDescriptor, WorkerCommand};
        let directory = Directory::new();
        let path = directory.path().join("plugin.dll");
        fs::write(&path, pe(Architecture::X86_64)).unwrap();
        let plugin = PluginDescriptor::new(&path, PluginFormat::Vst2);
        assert_eq!(
            plugin_runtime(&path, PluginFormat::Vst2).unwrap(),
            PluginRuntime::Windows
        );
        let missing = Host::new("native").worker_for(&plugin).unwrap_err();
        assert_eq!(
            missing.to_string(),
            "plugin needs a Windows worker; none is configured"
        );
        let expected = WorkerCommand::new("wine")
            .prefix_arg("foreign-worker.exe")
            .env("WINEPREFIX", "prefix");
        let host = Host::new("native")
            .with_runtime_worker(
                PluginRuntime::Windows,
                Architecture::X86_64,
                WorkerCommand::new("old"),
            )
            .with_runtime_worker(
                PluginRuntime::Windows,
                Architecture::X86_64,
                expected.clone(),
            );
        assert_eq!(host.worker_command_for(&plugin).unwrap(), expected);
        assert_eq!(host.worker_for(&plugin).unwrap(), Path::new("wine"));
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn windows_vst3_bundle_runtime_and_architecture_are_inspected() {
        let directory = Directory::new();
        let bundle = directory.path().join("Matrix.vst3");
        let binary = bundle.join("Contents/x86_64-win/Matrix.vst3");
        fs::create_dir_all(binary.parent().unwrap()).unwrap();
        fs::write(&binary, pe(Architecture::X86_64)).unwrap();
        assert_eq!(
            plugin_runtime(&bundle, PluginFormat::Vst3).unwrap(),
            PluginRuntime::Windows
        );
        assert_eq!(
            plugin_architectures(&bundle, PluginFormat::Vst3).unwrap(),
            [Architecture::X86_64]
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn native_vst3_binary_keeps_windows_slices_out_of_native_selection() {
        use crate::{Host, PluginDescriptor};
        let directory = Directory::new();
        let bundle = directory.path().join("Matrix.vst3");
        let local = match Architecture::host() {
            Architecture::Aarch64 => Architecture::X86_64,
            Architecture::X86 | Architecture::X86_64 => Architecture::Aarch64,
        };
        let local_folder = match local {
            Architecture::X86 => "i386-linux",
            Architecture::X86_64 => "x86_64-linux",
            Architecture::Aarch64 => "aarch64-linux",
        };
        let windows_folder = match Architecture::host() {
            Architecture::X86 => "x86-win",
            Architecture::X86_64 => "x86_64-win",
            Architecture::Aarch64 => "arm64-win",
        };
        let native = bundle.join("Contents").join(local_folder).join("Matrix.so");
        let windows = bundle
            .join("Contents")
            .join(windows_folder)
            .join("Matrix.vst3");
        fs::create_dir_all(native.parent().unwrap()).unwrap();
        fs::create_dir_all(windows.parent().unwrap()).unwrap();
        fs::write(native, elf(local)).unwrap();
        fs::write(windows, pe(Architecture::host())).unwrap();
        assert_eq!(
            plugin_runtime(&bundle, PluginFormat::Vst3).unwrap(),
            PluginRuntime::Native
        );
        assert_eq!(
            plugin_architectures(&bundle, PluginFormat::Vst3).unwrap(),
            [local]
        );
        assert!(
            Host::new("native")
                .worker_for(&PluginDescriptor::new(bundle, PluginFormat::Vst3))
                .is_err()
        );
    }

    #[test]
    fn architecture_errors_distinguish_io_invalid_headers_and_start_failure() {
        let directory = Directory::new();
        let missing = plugin_architectures(&directory.path().join("missing"), PluginFormat::Vst2)
            .unwrap_err();
        assert_eq!(missing.kind(), StartErrorKind::Io);

        let invalid_path = directory.path().join("invalid");
        fs::write(&invalid_path, b"not a plugin binary").unwrap();
        let invalid = plugin_architectures(&invalid_path, PluginFormat::Vst2).unwrap_err();
        assert_eq!(invalid.kind(), StartErrorKind::InvalidInput);
        assert_eq!(
            invalid.to_string(),
            "unsupported or truncated plugin binary header"
        );

        let empty_bundle = directory.path().join("empty.vst3");
        fs::create_dir(&empty_bundle).unwrap();
        let start = plugin_architectures(&empty_bundle, PluginFormat::Vst3).unwrap_err();
        assert_eq!(start.kind(), StartErrorKind::Start);
        assert_eq!(
            start.to_string(),
            "plugin bundle has no binary for this platform"
        );
    }

    #[test]
    fn pe_architectures_and_bounds() {
        let mut header = [0; 128];
        header[..2].copy_from_slice(b"MZ");
        header[0x3c..0x40].copy_from_slice(&64u32.to_le_bytes());
        header[64..68].copy_from_slice(b"PE\0\0");
        for (machine, architecture) in [
            (0x014cu16, Architecture::X86),
            (0x8664, Architecture::X86_64),
            (0xaa64, Architecture::Aarch64),
        ] {
            header[68..70].copy_from_slice(&machine.to_le_bytes());
            assert_eq!(parse(&header).unwrap(), [architecture]);
        }
        assert!(parse(&header[..69]).is_err());
        header[68..70].copy_from_slice(&0xffffu16.to_le_bytes());
        assert!(parse(&header).is_err());
        header[0x3c..0x40].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(parse(&header).is_err());
        header[0x3c..0x40].copy_from_slice(&4096u32.to_le_bytes());
        let directory = Directory::new();
        let path = directory.path().join("large.dll");
        let mut file = header.to_vec();
        file.resize(4102, 0);
        file[4096..4100].copy_from_slice(b"PE\0\0");
        file[4100..4102].copy_from_slice(&0x8664u16.to_le_bytes());
        fs::write(&path, file).unwrap();
        assert!(plugin_architectures(&path, PluginFormat::Vst2).is_err());
    }

    #[test]
    fn elf_architectures_and_invalid_headers() {
        for architecture in [
            Architecture::X86,
            Architecture::X86_64,
            Architecture::Aarch64,
        ] {
            let mut header = elf(architecture);
            assert_eq!(parse(&header).unwrap(), [architecture]);
            assert!(parse(&header[..19]).is_err());
            header[5] = 2;
            assert!(parse(&header).is_err());
            header[5] = 1;
            header[18..20].copy_from_slice(&0xffffu16.to_le_bytes());
            assert!(parse(&header).is_err());
        }
        for length in 0..4 {
            assert!(parse(&[0; 4][..length]).is_err());
        }
        assert!(parse(b"not a binary").is_err());
    }

    #[cfg(target_os = "android")]
    #[test]
    fn android_distinguishes_bionic_and_glibc_linux_binaries() {
        use crate::{Host, PluginDescriptor, WorkerCommand};
        let directory = Directory::new();
        let vst2 = directory.path().join("plugin.so");
        fs::write(&vst2, dynamic_elf(b"libc.so")).unwrap();
        assert_eq!(
            plugin_architectures(&vst2, PluginFormat::Vst2).unwrap(),
            [Architecture::Aarch64]
        );
        assert_eq!(
            plugin_runtime(&vst2, PluginFormat::Vst2).unwrap(),
            PluginRuntime::Native
        );
        fs::write(&vst2, dynamic_elf(b"libc.so.6")).unwrap();
        assert_eq!(
            plugin_runtime(&vst2, PluginFormat::Vst2).unwrap(),
            PluginRuntime::LinuxGlibc
        );
        assert_eq!(
            plugin_architectures(&vst2, PluginFormat::Vst2).unwrap(),
            [Architecture::Aarch64]
        );
        let plugin = PluginDescriptor::new(&vst2, PluginFormat::Vst2);
        assert_eq!(
            Host::new("native")
                .worker_for(&plugin)
                .unwrap_err()
                .to_string(),
            "plugin needs a glibc Linux worker; none is configured"
        );
        let command = WorkerCommand::new("ld-linux-aarch64.so.1")
            .prefix_arg("--library-path")
            .prefix_arg("glibc")
            .prefix_arg("worker");
        assert_eq!(
            Host::new("native")
                .with_runtime_worker(
                    PluginRuntime::LinuxGlibc,
                    Architecture::Aarch64,
                    command.clone(),
                )
                .worker_command_for(&plugin)
                .unwrap(),
            command
        );

        let bundle = directory.path().join("Matrix.vst3");
        let binary = bundle.join("Contents/aarch64-linux/Matrix.so");
        fs::create_dir_all(binary.parent().unwrap()).unwrap();
        fs::write(&binary, dynamic_elf(b"libc.so")).unwrap();
        assert_eq!(
            plugin_runtime(&bundle, PluginFormat::Vst3).unwrap(),
            PluginRuntime::Native
        );
        fs::write(&binary, dynamic_elf(b"libc.so.6")).unwrap();
        assert_eq!(
            plugin_runtime(&bundle, PluginFormat::Vst3).unwrap(),
            PluginRuntime::LinuxGlibc
        );
    }

    #[test]
    fn mach_o_thin_and_universal() {
        for (magic, cpu, architecture) in [
            (0xfeedfaceu32, 7u32, Architecture::X86),
            (0xfeedfacf, 0x01000007, Architecture::X86_64),
            (0xfeedfacf, 0x0100000c, Architecture::Aarch64),
        ] {
            let header = [magic.to_le_bytes(), cpu.to_le_bytes()].concat();
            assert_eq!(parse(&header).unwrap(), [architecture]);
            assert!(parse(&header[..7]).is_err());
        }
        for magic in [0xcafebabe, 0xcafebabf] {
            let mut header = fat(magic, &[0x01000007, 0x0100000c, 0x01000007, 7]);
            assert_eq!(
                parse(&header).unwrap(),
                [
                    Architecture::X86_64,
                    Architecture::Aarch64,
                    Architecture::X86
                ]
            );
            assert!(parse(&header[..header.len() - 1]).is_err());
            header[4..8].copy_from_slice(&u32::MAX.to_be_bytes());
            assert!(parse(&header).is_err());
            assert!(parse(&fat(magic, &[])).is_err());
            assert!(parse(&fat(magic, &[123])).is_err());
        }
    }

    #[test]
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    fn vst3_bundle_merges_platform_binaries() {
        let directory = Directory::new();
        let bundle = directory.path().join("Matrix.vst3");
        #[cfg(target_os = "linux")]
        let (folders, name) = (["i386-linux", "x86_64-linux", "aarch64-linux"], "Matrix.so");
        #[cfg(target_os = "windows")]
        let (folders, name) = (["x86-win", "x86_64-win", "arm64-win"], "Matrix.vst3");
        let expected = [
            Architecture::X86,
            Architecture::X86_64,
            Architecture::Aarch64,
        ];
        fs::create_dir(&bundle).unwrap();
        assert!(plugin_architectures(&bundle, PluginFormat::Vst3).is_err());
        for (folder, architecture) in folders.into_iter().zip(expected) {
            let path = bundle.join("Contents").join(folder).join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, elf(architecture)).unwrap();
        }
        assert_eq!(
            plugin_architectures(&bundle, PluginFormat::Vst3).unwrap(),
            expected
        );
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn macos_bundles_resolve_executable() {
        let directory = Directory::new();
        for (extension, format) in [("vst", PluginFormat::Vst2), ("vst3", PluginFormat::Vst3)] {
            let bundle = directory.path().join(format!("Matrix.{extension}"));
            let path = bundle.join("Contents/MacOS/Matrix");
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, fat(0xcafebabe, &[0x01000007, 0x0100000c])).unwrap();
            assert_eq!(
                plugin_architectures(&bundle, format).unwrap(),
                [Architecture::X86_64, Architecture::Aarch64]
            );
        }
    }
}
