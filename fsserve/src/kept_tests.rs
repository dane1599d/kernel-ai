//! What an update restore keeps of `/system/state` (agents plan P4c-1): the
//! agents' roster, beside the rules, so a restore brings back no agent the
//! person removed.

use crate::tests::{ALICE, BLOCKS, Client};
use crate::*;
use kaifs::MemDisk;

#[test]
fn an_update_restore_keeps_the_agents_roster() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    let (state, updates) = (kabi::fs::SYSTEM_STATE, kabi::fs::SYSTEM_UPDATES);
    let open = |c: &mut Client, name: &str, how: How| {
        let request = Request::Open {
            path: name.into(),
            rights: (Rights::READ | Rights::WRITE).bits(),
            how,
        };
        c.call(ALICE, state, DIR_RIGHTS, request).1
    };
    let agents = open(&mut c, "agents", How::CreateFile).unwrap();
    c.write(&agents, 0, b"kai-agents 1\nnext 6\n");
    let (reply, _) = c.call(ALICE, updates, DIR_RIGHTS, Request::UpdateSnapshot);
    let Reply::Snapshot { id, .. } = reply else {
        panic!("{reply:?}");
    };
    // On the failed slot the roster went: the restore must not bring it back.
    let trash = Request::Trash {
        name: "agents".into(),
    };
    let reply = c.call(ALICE, state, DIR_RIGHTS, trash);
    assert!(matches!(reply.0, Reply::Done), "{reply:?}");
    let (reply, _) = c.call(ALICE, updates, DIR_RIGHTS, Request::UpdateRestore { id });
    assert!(matches!(reply, Reply::Committed { .. }), "{reply:?}");
    assert!(open(&mut c, "agents", How::Existing).is_none());
}
