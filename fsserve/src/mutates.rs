//! Which `kai-fs 1` requests change the filesystem: what `fs` writes out,
//! checks for another caller's action and commits before answering.

use fsproto::{How, Request};

/// Whether a request changes the filesystem.
pub(crate) fn changes(request: &Request) -> bool {
    match request {
        Request::Open { how, .. } => *how != How::Existing,
        Request::Write { .. }
        | Request::Truncate { .. }
        | Request::Rename { .. }
        | Request::Trash { .. }
        | Request::Begin { .. }
        | Request::Commit
        | Request::Abort
        | Request::Restore { .. }
        | Request::TrashRestore { .. }
        | Request::EmptyTrash
        | Request::Sync
        | Request::UpdateSnapshot
        | Request::UpdateRestore { .. }
        | Request::UpdateDrop { .. }
        | Request::SealedBegin { .. }
        | Request::SealedPush { .. }
        | Request::SealedFinish
        | Request::SealedRemove { .. }
        | Request::ModelHint { .. }
        | Request::WriteShm { .. }
        | Request::SealedPushShm { .. }
        | Request::Purge { .. }
        | Request::TrashDrop { .. } => true,
        Request::Stat
        | Request::List { .. }
        | Request::Read { .. }
        | Request::History
        | Request::Changes { .. }
        | Request::ChangesSince { .. }
        | Request::Df
        | Request::Generation
        | Request::TrashList { .. }
        | Request::ModelInfo { .. }
        | Request::ReadShm { .. }
        | Request::MemoryRoot
        | Request::Within => false,
    }
}
