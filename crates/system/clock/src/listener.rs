use super::{Error, Missed, Response, ResultKind, RunResult, time_zone, warn};
use crate::store::{STATE_FILE, Store};
use au_core::Ctx;
use jiff::Timestamp;
use rustix::event::{PollFd, PollFlags, poll};
use rustix::fs::inotify::{self, CreateFlags, ReadFlags, WatchFlags};
use rustix::io::Errno;
use rustix::time::{
    Itimerspec, TimerfdClockId, TimerfdFlags, TimerfdTimerFlags, Timespec, timerfd_create,
    timerfd_settime,
};
use std::io;
use std::mem::MaybeUninit;

pub(super) fn listen(
    store: &Store,
    zone: &str,
    warnings: &mut Vec<String>,
    ctx: &mut dyn Ctx<Response>,
) -> Result<(), Error> {
    time_zone(zone)?;
    if ctx.stopping() {
        return Ok(());
    }

    // Only one listener can claim and emit ticks for this data folder.
    let listener = store.open_lock(".listener")?;
    listener.try_lock().map_err(io::Error::from)?;
    let changes =
        inotify::init(CreateFlags::NONBLOCK | CreateFlags::CLOEXEC).map_err(io::Error::from)?;
    inotify::add_watch(&changes, &store.jobs, WatchFlags::MOVED_TO).map_err(io::Error::from)?;
    let timer = timerfd_create(
        TimerfdClockId::Realtime,
        TimerfdFlags::NONBLOCK | TimerfdFlags::CLOEXEC,
    )
    .map_err(io::Error::from)?;
    let mut buffer = [MaybeUninit::uninit(); 4096];
    let mut events = inotify::Reader::new(&changes, &mut buffer);

    let mut missed_through = Timestamp::now().as_millisecond();
    while !ctx.stopping() {
        let lock = store.lock(ctx)?;
        // Drain notifications for state that this snapshot already includes.
        drain_changes(&mut events)?;
        let mut state = store.read()?;
        let now = Timestamp::now().as_millisecond();
        let mut next = None;
        let mut changed = false;
        for (&id, entry) in &mut state.schedules {
            if ctx.stopping() {
                return Ok(());
            }
            ctx.progress();
            let due = (|| {
                let tz = time_zone(&entry.zone)?;
                let Some(mut due) = entry.next(&tz)? else {
                    return Ok(None);
                };
                if due <= missed_through.min(now) && entry.schedule.missed != Missed::Every {
                    due = entry.latest(due, missed_through.min(now), &tz)?;
                    if entry.schedule.missed == Missed::Skip {
                        entry.cursor_ms = due;
                        changed = true;
                        warn(
                            format!("Skipped missed ticks for schedule {id}"),
                            warnings,
                            ctx,
                        );
                        return entry.next(&tz);
                    }
                }
                Ok::<_, Error>(Some(due))
            })();
            match due {
                Ok(Some(due_ms)) => {
                    let candidate = (due_ms, id);
                    next = Some(next.map_or(candidate, |other| candidate.min(other)));
                }
                Ok(None) => {}
                Err(error) => {
                    let message =
                        format!("Cannot calculate the next tick for schedule {id}: {error}");
                    if !warnings.contains(&message) {
                        warn(message, warnings, ctx);
                    }
                }
            }
        }

        if ctx.stopping() {
            return Ok(());
        }
        if let Some((due_ms, id)) = next.filter(|(due_ms, _)| *due_ms <= now) {
            let entry = state.schedules.get_mut(&id).ok_or(Error::NotFound(id))?;
            entry.cursor_ms = due_ms;
            entry.schedule.last = Some(RunResult {
                due_ms,
                passed: false,
            });
            // Claim the occurrence before handing it off. If interrupted, leave
            // the failed result visible and avoid sending another tick for it.
            store.write(&state)?;
            drop(lock);
            ctx.emit(Response {
                result: ResultKind::Tick { id, due_ms },
                warnings: Vec::new(),
            });
            let lock = store.lock(ctx)?;
            let mut state = store.read()?;
            if let Some(entry) = state.schedules.get_mut(&id)
                && entry.cursor_ms == due_ms
                && entry
                    .schedule
                    .last
                    .is_some_and(|last| last.due_ms == due_ms)
            {
                entry.schedule.last = Some(RunResult {
                    due_ms,
                    passed: true,
                });
                store.write(&state)?;
            }
            drop(lock);
            ctx.progress();
            continue;
        }

        if changed {
            store.write(&state)?;
            drain_changes(&mut events)?;
        }
        let due_ms = next.map_or(0, |(due_ms, _)| due_ms);
        let specification = Itimerspec {
            it_interval: Timespec {
                tv_sec: 0,
                tv_nsec: 0,
            },
            it_value: Timespec {
                tv_sec: due_ms.div_euclid(1000),
                tv_nsec: due_ms.rem_euclid(1000) * 1_000_000,
            },
        };
        let flags = TimerfdTimerFlags::ABSTIME | TimerfdTimerFlags::CANCEL_ON_SET;
        match timerfd_settime(&timer, flags, &specification) {
            Ok(_) => {}
            Err(Errno::CANCELED) => {
                missed_through = Timestamp::now().as_millisecond();
                continue;
            }
            Err(error) => return Err(io::Error::from(error).into()),
        }
        drop(lock);
        while !ctx.stopping() {
            // Ctx has no stop notification handle. The timeout only checks
            // stopping; schedules are read on timer or file events.
            let timeout = Timespec {
                tv_sec: 1,
                tv_nsec: 0,
            };
            let mut fds = [
                PollFd::new(&timer, PollFlags::IN),
                PollFd::new(&changes, PollFlags::IN),
            ];
            match poll(&mut fds, Some(&timeout)) {
                Ok(0) | Err(Errno::INTR) => continue,
                Ok(_) => {}
                Err(error) => return Err(io::Error::from(error).into()),
            }
            if !fds[0].revents().is_empty() {
                match rustix::io::read(&timer, &mut [0_u8; 8]) {
                    Err(Errno::CANCELED) => missed_through = Timestamp::now().as_millisecond(),
                    Err(Errno::AGAIN | Errno::INTR) => continue,
                    Err(error) => return Err(io::Error::from(error).into()),
                    Ok(_) => {}
                }
            }
            if !fds[1].revents().is_empty()
                && !drain_changes(&mut events)?
                && fds[0].revents().is_empty()
            {
                continue;
            }
            break;
        }
    }
    Ok(())
}

fn drain_changes(events: &mut inotify::Reader<'_, &rustix::fd::OwnedFd>) -> io::Result<bool> {
    let mut changed = false;
    loop {
        match events.next() {
            Ok(event) => {
                let flags = event.events();
                if flags.intersects(ReadFlags::IGNORED | ReadFlags::UNMOUNT) {
                    return Err(io::Error::other("clock state folder is no longer watched"));
                }
                changed |= flags.contains(ReadFlags::QUEUE_OVERFLOW)
                    || event
                        .file_name()
                        .is_some_and(|name| name.to_bytes() == STATE_FILE.as_bytes());
            }
            Err(Errno::AGAIN) => return Ok(changed),
            Err(Errno::INTR) => {}
            Err(error) => return Err(error.into()),
        }
    }
}
