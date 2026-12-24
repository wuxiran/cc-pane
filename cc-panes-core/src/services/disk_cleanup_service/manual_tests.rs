use super::*;

/// 手动对着真实目录只读跑一遍：`DISK_SCAN_ROOT=/path cargo test ... -- --ignored --nocapture`
#[test]
#[ignore = "reads a real folder"]
fn report_real_folder() {
    let root = std::env::var("DISK_SCAN_ROOT").expect("DISK_SCAN_ROOT");
    let service = DiskCleanupService::new();
    let started = std::time::Instant::now();
    let report = service.scan(
        &[DiskScanRoot {
            path: root,
            registered: true,
        }],
        &HashMap::new(),
    );
    println!("scan {:?}", started.elapsed());
    for project in &report.projects {
        println!(
            "{} shared={} n={}",
            project.path,
            project.shared,
            project.artifacts.len()
        );
        for item in &project.artifacts {
            let started = std::time::Instant::now();
            let usage = service.measure(&item.path).expect("measure");
            println!(
                "  {:>8} MB shared={} MB {:>6?} {} {} vol={:?} use={:?} kept={:?}",
                usage.size_bytes >> 20,
                usage.shared_bytes >> 20,
                started.elapsed(),
                item.tool,
                item.path,
                item.volume,
                item.in_use_by,
                usage.kept
            );
        }
    }
    let started = std::time::Instant::now();
    let everything = report
        .projects
        .iter()
        .map(|project| project.artifacts.iter().map(|a| a.path.clone()).collect())
        .collect::<Vec<Vec<_>>>();
    let together = service.estimate(&[everything.concat()])[0];
    let by_project = service.estimate(&everything).iter().sum::<u64>();
    println!(
        "together {} MB, project by project {} MB, {:?}",
        together >> 20,
        by_project >> 20,
        started.elapsed()
    );
}
