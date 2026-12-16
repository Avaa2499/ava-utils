use super::*;
use crate::tests::Scratch;

#[test]
fn recovers_publication_on_either_side_of_the_rename() {
    let mut scratch = Scratch::new();
    let jobs = scratch.0.data_dir.join("jobs");
    fs::create_dir(&jobs).unwrap();
    let folder = scratch.0.data_dir.join("downloads");
    fs::create_dir(&folder).unwrap();
    let folder = folder.canonicalize().unwrap();

    for (job, already_renamed) in [("before", false), ("after", true)] {
        scratch.0.job_id = job.into();
        let part = part_path(&folder, &fingerprint(job));
        fs::write(&part, b"complete").unwrap();
        let pending = Pending {
            key: job_key(job),
            identity: Identity::from(&fs::metadata(&part).unwrap()),
            part,
            response: Response {
                path: folder.join(job),
                warnings: vec!["saved warning".into()],
            },
        };
        write_record(&jobs.join(".pending"), &pending).unwrap();
        if already_renamed {
            fs::rename(&pending.part, &pending.response.path).unwrap();
        }
        age_part_or_file(&pending);
        let response = scratch.get("invalid").unwrap();
        assert_eq!(response, pending.response);
        assert_eq!(fs::read(&response.path).unwrap(), b"complete");
        assert!(!pending.part.exists());
        assert!(!jobs.join(".pending").exists());
    }
}

fn age_part_or_file(pending: &Pending) {
    let path = if pending.part.exists() {
        &pending.part
    } else {
        &pending.response.path
    };
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(7 * 86_400))
        .unwrap();
}

#[test]
fn cleanup_keeps_a_part_named_by_a_failed_journal() {
    let mut scratch = Scratch::new();
    let data = scratch.0.data_dir.clone();
    let jobs = data.join("jobs");
    let folder = data.join("downloads");
    fs::create_dir_all(&jobs).unwrap();
    fs::create_dir_all(&folder).unwrap();
    let folder = folder.canonicalize().unwrap();
    let kept = part_path(&folder, &fingerprint("kept"));
    let other = part_path(&folder, &fingerprint("other"));
    fs::write(&kept, b"bytes").unwrap();
    fs::write(&other, b"bytes").unwrap();
    let pending = Pending {
        key: job_key("kept"),
        identity: Identity::from(&fs::metadata(&kept).unwrap()),
        part: kept.clone(),
        response: Response {
            path: data.join("elsewhere/file.txt"),
            warnings: Vec::new(),
        },
    };
    write_record(&jobs.join(".pending"), &pending).unwrap();
    recover(&jobs, &mut scratch.0).unwrap();
    assert!(!jobs.join(".pending").exists());
    assert!(scratch.0.logs.iter().any(|line| line.level == Level::Red));
    let protected = failed_parts(&jobs).unwrap();
    assert_eq!(protected, vec![kept.clone()]);
    for path in [&kept, &other] {
        File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(7_200))
            .unwrap();
    }
    let mut warnings = Vec::new();
    prune(
        &folder,
        None,
        Duration::from_secs(3_600),
        &protected,
        &mut scratch.0,
        &mut warnings,
    )
    .unwrap();
    assert!(kept.exists());
    assert!(!other.exists());
}
