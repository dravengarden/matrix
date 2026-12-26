//! Write once per phase. A lonely intent requires inspection of selection.
//! Never serialize input errors, worker output or unverified claim strings.
use super::*;
use std::cell::Cell;

// A command invoked from a terminal has no service stderr stream.
pub(crate) fn journal_line(row: &Value) {
    #[cfg(not(test))]
    {
        let sent = std::os::unix::net::UnixDatagram::unbound().and_then(|socket| {
            socket.set_nonblocking(true)?;
            socket.send_to(
                format!("SYSLOG_IDENTIFIER=matrix-view-release\nMESSAGE={row}").as_bytes(),
                "/run/systemd/journal/socket",
            )
        });
        if sent.is_ok() {
            return;
        }
    }
    eprintln!("{row}");
}

pub(crate) struct Attempt {
    dir: PathBuf,
    fields: Value,
    pub reason: std::rc::Rc<Cell<&'static str>>,
}

impl Attempt {
    fn entry(&self, phase: &str, reason: &str) -> Value {
        let mut row = self.fields.clone();
        row["time_ms"] = json!(chrono::Utc::now().timestamp_millis());
        row["phase"] = json!(phase);
        row["reason"] = json!(reason);
        row
    }

    fn append(&self, row: &Value) -> Result<()> {
        let name = format!(
            "{}-{}.json",
            row["attempt"].as_str().unwrap(),
            row["phase"].as_str().unwrap()
        );
        signer::durable(&self.dir, &name, row)
    }

    pub fn intent(&mut self, policy: &Policy, release: &Release, generation: u64) -> Result<()> {
        self.reason.set("invalid_release");
        let target = policy.verify(release)?;
        self.fields["generation"] = json!(generation);
        self.fields["commit"] = json!(target.commit);
        self.fields["number"] = json!(target.number);
        self.fields["review_calls"] = json!(target.review_calls);
        self.fields["artifact"] = json!(hex_sha256(release.artifact.as_bytes()));
        self.reason.set("history_unavailable");
        self.append(&self.entry("intent", "requested"))?;
        self.reason.set("admission_refused");
        Ok(())
    }
}

pub(crate) fn run<T>(
    root: &Path,
    action: &str,
    apply: impl FnOnce(&mut Attempt) -> Result<T>,
) -> Result<T> {
    let mut attempt = Attempt {
        dir: root.join("history"),
        fields: json!({"action":action,"attempt":format!("{:032x}",rand::random::<u128>()),
            "generation":null,"number":null,"commit":null,"review_calls":null,"artifact":null}),
        reason: std::rc::Rc::new(Cell::new("history_unavailable")),
    };
    let prepare = || -> Result<()> {
        #[cfg(not(test))]
        {
            ensure!(crate::local_operator::uid() == 0, "root operator required");
            require_root_path(root)?;
        }
        fs::create_dir_all(&attempt.dir)?;
        #[cfg(not(test))]
        require_root_path(&attempt.dir)?;
        fs::File::open(root)?.sync_all()?;
        Ok(())
    };
    if let Err(error) = prepare() {
        journal_line(&attempt.entry("refused", "history_unavailable"));
        return Err(error);
    }
    let result = apply(&mut attempt);
    if action == "status" && result.is_ok() {
        return result;
    }
    let row = match &result {
        Ok(_) => attempt.entry("applied", "completed"),
        Err(_) if attempt.reason.get() == "publication_uncertain" => {
            attempt.entry("uncertain", attempt.reason.get())
        }
        Err(_) => attempt.entry("refused", attempt.reason.get()),
    };
    let written = attempt.append(&row);
    let mut log = row;
    log["persisted"] = json!(written.is_ok());
    journal_line(&log);
    written.context("cannot record outcome, inspect selection before retry")?;
    result
}
