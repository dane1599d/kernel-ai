//! The test host's system answers: metrics, and the `models` app's replies, as
//! the Host methods of the same names give them.

use super::*;

impl FakeHost {
    pub(super) fn fake_metrics(&self) -> Result<Metrics, kabi::Error> {
        let mut m = Metrics::empty();
        m.cpus = 4;
        m.free_frames = 256 * 100;
        m.total_frames = 256 * 128;
        m.process_count = 1;
        m.processes[0].pid = 7;
        m.processes[0].name[..3].copy_from_slice(b"llm");
        m.processes[0].name_len = 3;
        if self.lists_services.get() {
            let services = self.services.borrow();
            let running = services
                .iter()
                .enumerate()
                .filter(|(_, (_, running))| *running)
                .map(|(i, (name, _))| (20 + i as u64, name.clone()));
            let procs = self.procs.borrow();
            let plain = procs
                .iter()
                .enumerate()
                .map(|(i, name)| (30 + i as u64, name.clone()));
            for (pid, name) in running.chain(plain) {
                let slot = &mut m.processes[m.process_count as usize];
                slot.pid = pid;
                slot.name[..name.len()].copy_from_slice(name.as_bytes());
                slot.name_len = name.len() as u64;
                m.process_count += 1;
            }
        }
        m.policy = self.policy.get().unwrap_or(policy::INTERACTIVE);
        m.running_policy = m.policy;
        Ok(m)
    }

    pub(super) fn fake_models(&self, request: &str) -> Result<String, String> {
        self.model_requests.borrow_mut().push(String::from(request));
        if let Some(answer) = self.model_answer.borrow().clone() {
            let ok = answer != "died";
            return ok.then_some(answer).ok_or("PeerClosed".into());
        }
        let mut m = self.models.borrow_mut();
        let words: Vec<&str> = request.split(' ').collect();
        Ok(match words.as_slice() {
            ["models"] => modelchan::listing::encode(&m),
            ["update"] => String::from("ok ready 2 v0.3.0"),
            // As `updated` has the kernel do: the Allow must come unspent.
            ["update", ..] => {
                let (_, badge, id) = modelchan::osupdate::parse(request).unwrap();
                let digest = termcore::once::digest_call(id, "update_install(2)");
                let spent = self.once_check(badge, &digest);
                spent.map_or("err Refused.", |()| "ok staged 2").into()
            }
            ["models", "import"] => String::from("ok importing fixture 4096"),
            // P5 task 9: the fixture may be downloaded; the 4B is too large
            // for this machine's memory.
            ["models", "offers"] => String::from(
                "kai-offers 1\nqwen3-4b-2507 0 stored 0 0\nfixture-dl 1 fits 0 0\nqwen3-8b 0 memory 6208 4096\n",
            ),
            ["models", "ask", "fixture-dl"] => {
                String::from("ok Download 12.0 MiB from models.kai.test")
            }
            ["models", "ask", "fixture-embedder"] => {
                String::from("ok Download 4.0 MiB from models.kai.test")
            }
            ["models", "ask", id] => format!("err the signed models role names no {id}"),
            ["models", "download", "fixture-dl"] => {
                String::from("ok downloading fixture-dl 12587009 models.kai.test")
            }
            ["models", "download", "fixture-embedder"] => format!(
                "ok downloading fixture-embedder 4198625 models.kai.test {}",
                comp_models::hex(&super::embedder_fetch::EMBEDDER)
            ),
            ["models", "use", hex] => {
                let sha = modelchan::listing::sha256(hex)?;
                match (m.store.running == Some(sha), m.next() == Some(sha)) {
                    (_, true) => String::from("ok already"),
                    (true, false) => {
                        m.store.next = None;
                        String::from("ok cancelled")
                    }
                    (false, false) => {
                        m.store.next = Some(sha);
                        format!("ok next {hex}")
                    }
                }
            }
            // The undo of a model_fetch: refused while the blob runs or is on
            // trial, as `updated` refuses it.
            ["models", "remove", hex] => {
                let sha = modelchan::listing::sha256(hex)?;
                if m.store.running == Some(sha) {
                    String::from("err it is the model running; use another first")
                } else if m.next() == Some(sha) {
                    String::from("err it is on trial for the next restart; undo that first")
                } else {
                    m.store.blobs.retain(|b| b.sha256 != sha);
                    String::from("ok removed")
                }
            }
            _ => String::from("err unknown request"),
        })
    }
}

impl FakeHost {
    /// The action log written as `fs` writes it: [`Host::log_write`].
    pub(super) fn fake_log_write(&self, text: &str) -> Result<(), LogFailed> {
        if self.log_fails.get() > 0 {
            self.log_fails.set(self.log_fails.get() - 1);
            return Err(LogFailed::Failed(String::from("the disk is full")));
        }
        // As `fs`: the open action's changes go, and its number is the next
        // commit's.
        if self.commit_refused.get()
            && let Some(open) = self.open_txn.take()
        {
            self.commit_refused.set(false);
            let (before, _) = self.txns.borrow_mut().remove(open);
            *self.files.borrow_mut() = before;
            let txn = open as u64 + 1;
            self.with_ledger(|l| {
                l.take_for_commit();
                l.commit_refused(txn);
            });
            return self.with_ledger(|l| {
                l.landed(Err(LogFailed::NotLanded {
                    txn,
                    why: String::from("Dropped(NoSpace)"),
                }))
            });
        }
        if let Some(answer) = self.unanswered_commit() {
            return answer;
        }
        // A line that lost its action another way (a drop, never a rollback)
        // says so, as `Files::land` does.
        self.with_ledger(|l| l.take_for_commit());
        if let Some(txn) = self.open_txn.get() {
            self.with_ledger(|l| l.committed(txn as u64 + 1));
        }
        self.log_only_commit();
        self.with_ledger(|l| l.landed(Ok(())))?;
        *self.log_disk.borrow_mut() = Some(text.into());
        self.log_writes.set(self.log_writes.get() + 1);
        self.open_txn.set(None);
        Ok(())
    }
}
