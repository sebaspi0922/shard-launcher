//! Windows decides by the `Subsystem` field of an executable whether it opens a console with it:
//! 2 is a window program and 3 a console one.
#![cfg(windows)]

#[test]
fn the_app_opens_without_a_console() {
    let exe = std::fs::read(env!("CARGO_BIN_EXE_shard-ui")).unwrap();
    let pe = u32::from_le_bytes(exe[0x3c..0x40].try_into().unwrap()) as usize;
    assert_eq!(&exe[pe..pe + 4], b"PE\0\0");
    // Signature (4), COFF header (20) and, in the optional header, `Subsystem` at 68.
    let field = pe + 4 + 20 + 68;
    let subsystem = u16::from_le_bytes(exe[field..field + 2].try_into().unwrap());
    assert_eq!(subsystem, 2, "shard-ui.exe opens a console window");
}
