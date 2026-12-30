//! The supervisor's `run` and `withdraw`: `pkg` starts a `start=pkg` app on a
//! package version, and takes one back out (`supervise::pkgrun`).

use super::{Service, now_ms, save, try_save};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use supervise::{Plan, Record, ServiceSpec, Start};
use user::{println, sys};

/// The plan's `start=local` line, which apps built here run on.
static LINE: spin::Mutex<Option<ServiceSpec>> = spin::Mutex::new(None);

pub(super) fn set_line(line: Option<ServiceSpec>) {
    *LINE.lock() = line;
}

/// Where `caller` may start app `name`, built here (`supervise::check_run_local`).
pub(super) fn place(
    services: &[Service],
    name: &str,
    caller: u64,
) -> Result<Option<usize>, &'static str> {
    let held: Vec<(&ServiceSpec, Option<u64>)> =
        services.iter().map(|s| (&s.spec, s.pid)).collect();
    supervise::check_run_local(name, LINE.lock().is_some(), &held, caller)
}

/// Whether `service` stays known: every line's, and an app built here until
/// its version is withdrawn and it has ended.
pub(super) fn kept(service: &Service) -> bool {
    service.spec.start != Start::Local || service.record.version.is_some() || service.pid.is_some()
}

/// `run <name> version=<label>` from `caller`: a `start=pkg` app on the package
/// version the store holder added, and only from that holder
/// (`supervise::check_run`). A running app keeps its version: swapping one is
/// comphost's, under probation. With `local` (`run-local`), an app built here,
/// which may be a new service on the `start=local` line, and which stays down
/// if it was down on that version (`supervise::stays_down`).
pub(super) fn run_package(
    services: &mut Vec<Service>,
    run: supervise::Run,
    local: bool,
    caller: u64,
) -> String {
    let checked = match local {
        true => place(services, run.name, caller),
        false => {
            let held: Vec<(&ServiceSpec, Option<u64>)> =
                services.iter().map(|s| (&s.spec, s.pid)).collect();
            supervise::check_run(run, &held, caller).map(Some)
        }
    };
    let index = match (checked, LINE.lock().as_ref()) {
        (Ok(Some(index)), _) => index,
        (Ok(None), Some(line)) => {
            let spec = Plan::local_app(line, run.name);
            services.push(Service::new(spec, Record::new(run.name), now_ms()));
            services.len() - 1
        }
        (Ok(None), None) => return String::from(supervise::NOT_PLANNED),
        (Err(why), _) => {
            println!("{:?} from pid {caller} refused: {why}", run.encode());
            return String::from(why);
        }
    };
    // A packaged agent's badge only as pkg told of it, on its agent=pkg line.
    let fits = supervise::check_run_agent(&run, &services[index].spec, &seen());
    if let Err(why) = fits {
        println!("{:?} from pid {caller} refused: {why}", run.encode());
        return String::from(why);
    }
    // Its network as pkg told of it with that badge (P5 task 14), passed at
    // each SPAWN: none for `net none`.
    let net = run
        .agent
        .and_then(|badge| seen().net(run.name, badge).map(String::from));
    let service = &mut services[index];
    let name = service.spec.name.clone();
    if service.pid.is_some() {
        let same = service.record.version.as_deref() == Some(run.version)
            && service.record.agent == run.agent
            && service.record.net.as_deref() == net.as_deref();
        return match same {
            true => String::from("ok"),
            false => String::from(supervise::RUNS_ANOTHER),
        };
    }
    if supervise::stays_down(&service.spec, &service.record, run.version) {
        // One that only waits out its restart delay opens again by itself.
        return String::from(match service.start_at_ms {
            Some(_) => "ok",
            None => supervise::STAYS_DOWN,
        });
    }
    service.record.version = Some(String::from(run.version));
    service.record.agent = run.agent;
    service.record.net = net;
    service.record.stopped = false;
    service.record.gave_up = false;
    service.start_at_ms = Some(now_ms());
    println!("{name} starts on package version {} for pkg", run.version);
    // Saved before the start too: a supervisor that dies between the two has a
    // successor that finds the app by its record, counts it and can end it.
    save(services);
    let service = &mut services[index];
    if service.spec.start != Start::Local {
        return String::from("ok");
    }
    // An app built here starts before the answer, which the person is told.
    let started = super::start(service, now_ms());
    if started.is_err() {
        // Told that it did not, so it does not open by itself a second later.
        service.start_at_ms = None;
    }
    save(services);
    match started {
        Ok(()) => String::from("ok"),
        Err(error) => format!("err it did not start: {error:?}"),
    }
}

/// The packaged agents' badges `pkg` told of (`installed-agent`, row P3); a
/// restarted supervisor starts from its saved records' ([`restore_seen`]).
static SEEN: spin::Mutex<Option<supervise::Seen>> = spin::Mutex::new(None);

/// What a restarted supervisor knew of agents' badges: its saved records'.
pub(super) fn restore_seen(records: &[supervise::Record]) {
    *SEEN.lock() = Some(supervise::Seen::restore(records));
}

fn seen() -> supervise::Seen {
    SEEN.lock().clone().unwrap_or_default()
}

/// `installed-agent <name> badge=<n>` from `caller`: only from the holder of
/// `/system/pkg` (`supervise::check_run_name`), for an agent=pkg line.
pub(super) fn installed_agent(
    services: &mut [Service],
    installed: supervise::InstalledAgent,
    caller: u64,
) -> String {
    let held: Vec<(&ServiceSpec, Option<u64>)> =
        services.iter().map(|s| (&s.spec, s.pid)).collect();
    let index = match supervise::check_run_name(installed.name, &held, caller) {
        Ok(index) => index,
        Err(why) => {
            println!("{:?} from pid {caller} refused: {why}", installed.encode());
            return String::from(why);
        }
    };
    // Why its network is refused, by name; the check below is the gate.
    if let Some(net) = installed.net {
        let spec = &services[index].spec;
        let checked =
            supervise::agentnet::check(net, spec.agent_pkg, spec.netdest.as_ref(), spec.net_mib);
        if let Err(why) = checked {
            println!("{}: agent net refused: {why}", installed.name);
        }
    }
    let mut seen = SEEN.lock();
    let seen = seen.get_or_insert_with(Default::default);
    match seen.install(installed, &services[index].spec) {
        Ok(()) => String::from("ok"),
        Err(why) => {
            println!("{:?} refused: {why}", installed.encode());
            String::from(why)
        }
    }
}

/// `withdraw <name> version=<label>` from `caller`: the store holder took that
/// package version back out (an undo), so the `start=pkg` app ends if it runs
/// it and waits for `pkg` to name a version again, its end counted as no crash
/// (`withdrawn`). Only from that holder (`supervise::check_run`); an app on
/// another version keeps running, unless it was built here
/// (`supervise::withdraws`). Until the app's exit is seen its pid stays
/// set, so a `run` arriving in that gap is RUNS_ANOTHER, which `pkg` may retry.
pub(super) fn withdraw_package(
    services: &mut Vec<Service>,
    withdraw: supervise::Run,
    caller: u64,
) -> String {
    let held: Vec<(&ServiceSpec, Option<u64>)> =
        services.iter().map(|s| (&s.spec, s.pid)).collect();
    // With no line, only an app already on it is found.
    let found = supervise::check_run_local(withdraw.name, false, &held, caller);
    let index = match found.and_then(|at| at.ok_or(supervise::NOT_PLANNED)) {
        Ok(index) => index,
        Err(why) => {
            println!(
                "{:?} from pid {caller} refused: {why}",
                withdraw.encode_withdraw()
            );
            return String::from(why);
        }
    };
    let service = &mut services[index];
    if !supervise::withdraws(&service.spec, &service.record, withdraw.version) {
        return String::from("ok");
    }
    let name = service.spec.name.clone();
    // Saved cleared before the app is ended: a supervisor that dies in
    // between must not restart the withdrawn version. A failed save puts the
    // version back and ends nothing; a failed kill puts it back and
    // saves it again.
    let pid = service.pid;
    service.withdrawn = pid.is_some();
    let withdrawn = supervise::withdraw_saving_first(
        services.as_mut_slice(),
        |services| services[index].record.version.take(),
        |services, version| services[index].record.version = version,
        try_save,
        |services| match services[index].pid {
            Some(pid) => sys::kill(pid).map(drop),
            None => Ok(()),
        },
    );
    let service = &mut services[index];
    if let Err(error) = withdrawn {
        // Either way the record is as it was before the withdraw, so the
        // same withdraw from pkg takes the same path again.
        service.withdrawn = false;
        let (line, reply) = error.report(&name, withdraw.version, pid);
        println!("{line}");
        return reply;
    }
    service.start_at_ms = None;
    println!(
        "{name} ends: pkg took package version {} back out",
        withdraw.version
    );
    services.retain(kept);
    String::from("ok")
}
