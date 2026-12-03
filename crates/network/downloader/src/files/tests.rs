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
