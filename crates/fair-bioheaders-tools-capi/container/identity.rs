// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Build-only identity reader, linked against the archive shipped by the image.
//! The candidate receives its output, not this executable or a version override.

unsafe extern "C" {
    fn fh_abi_major() -> u32;
    fn fh_abi_minor() -> u32;
    fn fh_engine_version(p: *mut *const u8, n: *mut usize) -> i32;
}

fn artifact_identity() -> Result<(String, u32, u32), String> {
    let mut p = std::ptr::null();
    let mut n = 0;
    let rc = unsafe { fh_engine_version(&mut p, &mut n) };
    if rc != 0 || p.is_null() || n == 0 {
        return Err(format!("cannot read compiled engine identity (rc={rc})"));
    }
    // The C ABI guarantees a static byte string for this function.
    let bytes = unsafe { std::slice::from_raw_parts(p, n) };
    let version = std::str::from_utf8(bytes).map_err(|e| e.to_string())?;
    if version.contains(['\r', '\n']) {
        return Err("engine version must be a single provenance value".into());
    }
    Ok((version.to_owned(), unsafe { fh_abi_major() }, unsafe {
        fh_abi_minor()
    }))
}

fn main() {
    match artifact_identity() {
        Ok((version, major, minor)) => println!("engine_version={version}\nabi={major}.{minor}"),
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    // An independently versioned C-ABI provider proves the reader does not pin
    // today's engine/ABI literals. The production binary links libfhcore.a.
    #[unsafe(no_mangle)]
    extern "C" fn fh_abi_major() -> u32 {
        7
    }
    #[unsafe(no_mangle)]
    extern "C" fn fh_abi_minor() -> u32 {
        9
    }
    #[unsafe(no_mangle)]
    unsafe extern "C" fn fh_engine_version(p: *mut *const u8, n: *mut usize) -> i32 {
        let version = b"41.42.43-probe";
        unsafe {
            *p = version.as_ptr();
            *n = version.len();
        }
        0
    }
    #[test]
    fn follows_linked_provider_across_engine_and_abi_versions() {
        assert_eq!(
            super::artifact_identity().unwrap(),
            ("41.42.43-probe".to_owned(), 7, 9)
        );
    }
}
