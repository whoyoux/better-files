#[allow(dead_code)]
#[path = "../src/files.rs"]
mod files;
use std::time::Instant;
fn main() {
    let dir = std::env::args_os().nth(1).unwrap();
    let dir = std::path::Path::new(&dir);
    let size = std::fs::read_dir(dir).unwrap().count();
    assert!(size >= 128, "Use a directory with at least 128 entries");
    let mut batches = vec![];
    let mut totals = vec![];
    for i in 0..=50 {
        let start = Instant::now();
        let mut first = 0;
        let entries = files::scan(
            dir,
            |batch| {
                assert_eq!(batch.len(), 128);
                first = start.elapsed().as_micros()
            },
            || false,
        )
        .unwrap();
        let mut tab = files::Tab::new(dir.into());
        tab.entries = entries;
        tab.rebuild(true);
        assert_eq!(tab.visible.len(), size);
        if i > 0 {
            batches.push(first);
            totals.push(start.elapsed().as_micros());
        }
    }
    for (label, mut samples) in [("preview", batches), ("full", totals)] {
        samples.sort_unstable();
        println!(
            "{size} {label}: p50 {}us p95 {}us",
            samples[24], samples[47]
        );
    }
}
