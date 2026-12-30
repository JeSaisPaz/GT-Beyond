//! The builder is also the helper the launcher runs a mod's converter in.

use discbox::{Disc, Fault, FileKind, HELPER_MODE, Helper, Job, Limits, Makes, Output, Picture};

/// A disc with nothing on it and an output that takes nothing.
struct Nothing;

impl Disc for Nothing {
    fn size(&self) -> u64 {
        0
    }
    fn read(&mut self, _: u64, _: &mut [u8]) -> std::io::Result<usize> {
        Ok(0)
    }
    fn file(&mut self, _: &str) -> Option<(u64, u64)> {
        None
    }
}

impl Output for Nothing {
    fn track_open(&mut self, _: &str) -> Result<(), Fault> {
        Ok(())
    }
    fn track_section(&mut self, _: u32, _: &[u8]) -> Result<(), Fault> {
        Ok(())
    }
    fn track_picture(&mut self, _: Picture) -> Result<(), Fault> {
        Ok(())
    }
    fn track_close(&mut self) -> Result<(), Fault> {
        Ok(())
    }
    fn file_open(&mut self, _: FileKind, _: &str) -> Result<(), Fault> {
        Ok(())
    }
    fn file_write(&mut self, _: &[u8]) -> Result<(), Fault> {
        Ok(())
    }
    fn file_close(&mut self) -> Result<(), Fault> {
        Ok(())
    }
}

#[test]
fn the_builder_runs_a_converter_locked_in() {
    let converter = wat::parse_str(
        r#"(module (memory (export "memory") 1) (func (export "abi") (result i32) i32.const 1) (func (export "convert")))"#,
    )
    .unwrap();
    let helper = Helper {
        program: env!("CARGO_BIN_EXE_gt-build").into(),
        mode: HELPER_MODE.into(),
        container: "GTBeyond.ConverterTest".into(),
    };
    let limits = Limits::new(Makes::default(), 1 << 20);
    let made = discbox::run_apart(
        &helper,
        &converter,
        &mut Nothing,
        &mut Nothing,
        &limits,
        &Job::default(),
    )
    .unwrap();
    assert!(!made.unlocked, "this system did not lock the helper in");
}
