//! The release gate for uninstalling: **is nothing left, whatever was running?**
//!
//! Uninstalling is asked of the installed copy more often than not, and Windows
//! does not delete a program that runs. Up to v0.50 the copy asked was renamed
//! where it stood and left there for good, under a line that said "Removed"; a
//! viewer open beside it stopped the uninstall half way.
//!
//! Every process here has a tag of its own, which keeps what it registers out
//! of the real registry (see `install::sandboxed`), and files of its own.

#![cfg(windows)]

mod common;

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use tempfile::TempDir;

/// A machine of the test's own, as far as installing is concerned.
struct Machine {
    dir: TempDir,
    tag: String,
}

impl Machine {
    fn with_nitid(name: &str) -> Self {
        let machine = Self {
            dir: tempfile::tempdir().expect("a scratch directory"),
            tag: format!("install{}{name}", std::process::id()),
        };
        let said = machine.run(Path::new(env!("CARGO_BIN_EXE_nitid")), "install");
        assert!(said.status.success(), "{}", text(&said));
        machine
    }

    fn command(&self, program: &Path) -> Command {
        let mut command = Command::new(program);
        // What is in use is moved to the temporary folder: to one that goes
        // with the test.
        common::keep_data_in(&mut command, self.dir.path())
            .env("NITID_INSTANCE_ID", &self.tag)
            .env("NITID_UPDATE_FEED", "http://127.0.0.1:9")
            .env("NITID_WINDOWS_DRAWS", "")
            .env("TEMP", self.temporary())
            .env("TMP", self.temporary())
            .stdin(Stdio::null());
        command
    }

    fn run(&self, program: &Path, argument: &str) -> Output {
        std::fs::create_dir_all(self.temporary()).expect("a temporary folder");
        self.command(program).arg(argument).output().expect("running nitid")
    }

    fn program(&self) -> PathBuf {
        self.dir.path().join(r"Programs\nitid")
    }

    fn temporary(&self) -> PathBuf {
        self.dir.path().join("temporary")
    }

    /// The names of what an uninstall put aside.
    fn aside(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(self.temporary())
            .expect("the temporary folder")
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with("nitid-removed-"))
            .collect();
        names.sort();
        names
    }
}

fn text(output: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr))
}

/// The copy that is asked to uninstall runs from the folder it removes.
#[test]
fn the_installed_copy_uninstalls_itself() {
    let machine = Machine::with_nitid("itself");
    let said = machine.run(&machine.program().join("nitid.exe"), "uninstall");
    assert!(said.status.success(), "{}", text(&said));
    assert!(!machine.program().exists(), "the folder is still there: {}", text(&said));
    let aside = machine.aside();
    assert!(aside.len() == 1 && aside[0].ends_with("-nitid.exe"), "{aside:?}");
}

/// Ended however the test ends.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A viewer somebody has open goes on, and is not what the uninstall stops at.
#[test]
fn a_viewer_left_open_does_not_stop_it() {
    let machine = Machine::with_nitid("open");
    let picture = machine.dir.path().join("picture.png");
    image::RgbImage::from_pixel(64, 48, image::Rgb([90, 120, 30]))
        .save(&picture)
        .expect("writing a picture");
    let mut viewer = Running(
        machine
            .command(&machine.program().join("nitidw.exe"))
            .arg(&picture)
            .env("NITID_NO_SINGLE_INSTANCE", "1")
            .spawn()
            .expect("starting the viewer"),
    );
    // Its settings are read and its window is up before the files go.
    std::thread::sleep(Duration::from_millis(1500));

    let said = machine.run(Path::new(env!("CARGO_BIN_EXE_nitid")), "uninstall");
    assert!(said.status.success(), "{}", text(&said));
    assert!(!machine.program().exists(), "the folder is still there: {}", text(&said));
    assert!(viewer.0.try_wait().expect("asking about the viewer").is_none(), "the viewer was closed");
    let aside = machine.aside();
    assert!(aside.len() == 1 && aside[0].ends_with("-nitidw.exe"), "{aside:?}");

    // Only the viewer kept it: with that gone, whoever clears the temporary
    // folder can.
    drop(viewer);
    let deadline = Instant::now() + Duration::from_secs(10);
    while std::fs::remove_file(machine.temporary().join(&aside[0])).is_err() {
        assert!(Instant::now() < deadline, "the file is held by something else");
        std::thread::sleep(Duration::from_millis(50));
    }
}
