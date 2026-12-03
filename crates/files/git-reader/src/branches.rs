use super::*;
use gix::remote::Direction;

pub(super) fn read(
    repo: &gix::Repository,
    ctx: &mut dyn Ctx<Response>,
    warnings: &mut Vec<String>,
) -> Result<Vec<Branch>, Error> {
    let head = repo.head_name()?;
    let refs = repo.references()?;
    let mut branches = Vec::new();
    for (kind, iter) in [
        (BranchKind::Local, refs.local_branches()?),
        (BranchKind::RemoteTracking, refs.remote_branches()?),
    ] {
        for reference in iter {
            check_stopping(ctx)?;
            ctx.progress();
            let mut reference = match reference {
                Ok(reference) => reference,
                Err(error) => {
                    warn(ctx, warnings, format!("Cannot read branch: {error}"));
                    continue;
                }
            };
            // Remote HEAD is an alias for a branch.
            if kind == BranchKind::RemoteTracking && reference.try_id().is_none() {
                continue;
            }
            let target = match reference.peel_to_commit() {
                Ok(commit) => commit.id,
                Err(error) => {
                    warn(
                        ctx,
                        warnings,
                        format!("Cannot read branch {}: {error}", reference.name().as_bstr()),
                    );
                    continue;
                }
            };
            let mut branch = Branch {
                name: reference.name().shorten().to_vec(),
                target: target.to_string(),
                current: head
                    .as_ref()
                    .is_some_and(|head| head.as_ref() == reference.name()),
                kind,
                upstream: None,
                ahead_behind: None,
            };
            if kind == BranchKind::Local {
                match reference.remote_tracking_ref_name(Direction::Fetch) {
                    Some(Ok(name)) => {
                        branch.upstream = Some(name.shorten().to_vec());
                        let counts = (|| {
                            let base = repo.find_reference(name.as_bstr())?.peel_to_commit()?.id;
                            repo.ahead_behind_counts(target, base)
                        })();
                        match counts {
                            Ok(counts) => {
                                branch.ahead_behind = Some(AheadBehind {
                                    ahead: counts.ahead as u64,
                                    behind: counts.behind as u64,
                                })
                            }
                            Err(error) => warn(
                                ctx,
                                warnings,
                                format!(
                                    "Cannot compare branch {} to {name}: {error}",
                                    reference.name().as_bstr()
                                ),
                            ),
                        }
                    }
                    Some(Err(error)) => warn(
                        ctx,
                        warnings,
                        format!(
                            "Cannot read upstream for {}: {error}",
                            reference.name().as_bstr()
                        ),
                    ),
                    None => {}
                }
            }
            branches.push(branch);
        }
    }
    branches.sort_unstable_by(|a, b| a.kind.cmp(&b.kind).then_with(|| a.name.cmp(&b.name)));
    Ok(branches)
}
