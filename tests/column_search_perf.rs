use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use kite_core::fs::{SortSpec, search_directory};

fn temporary_root(label: &str) -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "kite-column-search-{label}-{}-{nonce}",
        std::process::id()
    ));
    fs::create_dir_all(&root).expect("create temporary root");
    root
}

fn cleanup(root: &Path) {
    let _ = fs::remove_dir_all(root);
}

#[test]
fn search_index_refreshes_after_watched_directory_changes() {
    let root = temporary_root("watch");
    fs::write(root.join("needle-one.txt"), b"one").expect("write first match");
    let cancel = AtomicBool::new(false);

    let first = search_directory(&root, "needle", SortSpec::default(), &cancel)
        .expect("initial cached search")
        .expect("initial search result");
    assert_eq!(first.entries.len(), 1);

    fs::write(root.join("needle-two.txt"), b"two").expect("write second match");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let result = search_directory(&root, "needle", SortSpec::default(), &cancel)
            .expect("refreshed cached search")
            .expect("refreshed search result");
        if result.entries.len() == 2 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "directory search cache did not observe the watched change"
        );
        std::thread::sleep(Duration::from_millis(20));
    }

    cleanup(&root);
}

#[test]
#[ignore = "run explicitly for the runtime performance matrix"]
fn benchmark_search_directory_100000() {
    const ENTRY_COUNT: usize = 100_000;
    const FILES_PER_DIRECTORY: usize = 100;
    const SAMPLES: usize = 30;
    const WARMUPS: usize = 3;

    let root = temporary_root("100000");
    for bucket in 0..ENTRY_COUNT.div_ceil(FILES_PER_DIRECTORY) {
        fs::create_dir_all(root.join(format!("bucket-{bucket:05}")))
            .expect("create benchmark bucket");
    }
    for index in 0..ENTRY_COUNT {
        let bucket = index / FILES_PER_DIRECTORY;
        let name = if index % 101 == 0 {
            format!("needle-{index:06}.txt")
        } else {
            format!("file-{index:06}.txt")
        };
        fs::write(root.join(format!("bucket-{bucket:05}")).join(name), b"x")
            .expect("write benchmark entry");
    }

    let cancel = AtomicBool::new(false);
    let cold_started = Instant::now();
    let cold = search_directory(&root, "needle", SortSpec::default(), &cancel)
        .expect("cold benchmark search")
        .expect("cold search result");
    let cold_ms = cold_started.elapsed().as_secs_f64() * 1_000.0;
    let expected_matches = cold.entries.len();
    assert_eq!(expected_matches, 991);

    let mut samples = Vec::with_capacity(SAMPLES);
    for iteration in 0..(WARMUPS + SAMPLES) {
        let started = Instant::now();
        let snapshot = search_directory(&root, "needle", SortSpec::default(), &cancel)
            .expect("warm benchmark search")
            .expect("warm search result");
        let elapsed_ms = started.elapsed().as_secs_f64() * 1_000.0;
        assert_eq!(snapshot.entries.len(), expected_matches);
        if iteration >= WARMUPS {
            samples.push(elapsed_ms);
        }
    }
    samples.sort_by(f64::total_cmp);
    let percentile = |fraction: f64| {
        let index = ((samples.len() - 1) as f64 * fraction).round() as usize;
        samples[index]
    };
    eprintln!(
        "search_directory_100000: cold={cold_ms:.3} ms p50={:.3} ms p95={:.3} ms min={:.3} ms max={:.3} ms n={}",
        percentile(0.50),
        percentile(0.95),
        samples[0],
        samples[samples.len() - 1],
        samples.len()
    );

    cleanup(&root);
}
