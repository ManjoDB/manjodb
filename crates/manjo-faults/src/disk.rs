//! Makes every disk call of a store fail, one at a time, on Linux.
//!
//! A child makes a few commits while one call to the system fails: a write, a
//! flush, a change of the file's length, space set aside for it, or a rename. It
//! checks what the store says and does next. If the disk was full, it gets space
//! again, and the same child has to go on. Then the parent opens the files without
//! the fault, and checks what is in them (RFC-0004 §9).

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use manjo_graph::store::{Error, Store};

use crate::kill::{copy_folder, patiently};
use crate::open;
use crate::workload::{Mode, State, Work, check, commits, same};

/// Commits in the store that a run starts from, if it does not make a new one.
const BEFORE: u64 = 4;
/// Commits a child makes.
const COMMITS: u64 = 6;

/// How a call fails.
const WAYS: [&str; 3] = ["eio", "full", "short"];

/// What a child says to standard error when it has nothing more to say.
const CLOSING: &str = "closing";

/// What a run is about.
#[derive(Clone, Debug)]
pub struct Settings {
    /// The `crash` program, which is run again as each child.
    pub program: PathBuf,
    /// How many children at once.
    pub jobs: usize,
    /// Fails only one call in this many, and each one that makes the file grow.
    pub every: usize,
    /// Decides what is written.
    pub seed: u64,
    /// Where the stores go.
    pub folder: PathBuf,
}

/// What came of failed calls.
#[derive(Clone, Debug, Default)]
pub struct Report {
    /// How many calls failed, one for each child.
    pub calls: u32,
    /// How often each call led to each answer.
    pub answers: BTreeMap<String, u32>,
    /// What went wrong.
    pub failures: Vec<String>,
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} failed calls, {} failures",
            self.calls,
            self.failures.len()
        )?;
        for (answer, times) in &self.answers {
            write!(f, "\n  {times:5}  {answer}")?;
        }
        for failure in &self.failures {
            write!(f, "\n{failure}")?;
        }
        Ok(())
    }
}

struct Case {
    new: bool,
    way: &'static str,
    stay: bool,
    at: u32,
}

/// Fails every call once in every way.
///
/// # Errors
///
/// When the harness itself cannot work, such as without a C compiler.
pub fn run(settings: &Settings) -> Result<Report, String> {
    if !cfg!(target_os = "linux") {
        return Err("this works on Linux only".to_owned());
    }
    let text = |error: std::io::Error| error.to_string();
    let folder = std::path::absolute(&settings.folder).map_err(text)?;
    std::fs::create_dir_all(&folder).map_err(text)?;
    let library = folder.join("fail.so");
    let source = folder.join("fail.c");
    std::fs::write(&source, include_str!("fail.c")).map_err(text)?;
    let mut compile = Command::new("cc");
    compile.args(["-shared", "-fPIC", "-O1", "-o"]);
    compile.arg(&library).arg(&source).arg("-ldl");
    let built = compile.spawn().and_then(|mut cc| cc.wait());
    if !built.map_err(|error| format!("cc: {error}"))?.success() {
        return Err("cc could not build fail.c".to_owned());
    }

    // A store whose program died, so that opening it repairs it.
    let killed = folder.join("killed");
    let mut child = Command::new(&settings.program);
    child.arg("attempt");
    child.arg(&killed).arg(settings.seed.to_string());
    child.args([&BEFORE.to_string(), "die"]);
    child.stdout(Stdio::null()).stderr(Stdio::null());
    let mut child = child.spawn().map_err(text)?;
    child.wait().map_err(text)?;

    let mut cases = Vec::new();
    for new in [true, false] {
        let none = Case {
            new,
            way: "eio",
            stay: false,
            at: 0,
        };
        let seen = attempt(settings, &folder, &library, &none)?;
        if seen.calls < 20 || seen.growing.is_empty() {
            let (calls, growing) = (seen.calls, seen.growing.len());
            return Err(format!(
                "only {calls} calls were seen, {growing} of them growing"
            ));
        }
        for way in WAYS {
            for stay in [false, true] {
                let sampled = |at: &u32| (*at as usize - 1).is_multiple_of(settings.every);
                let calls = (1..=seen.calls).filter(|at| sampled(at) || seen.growing.contains(at));
                cases.extend(calls.map(|at| Case { new, way, stay, at }));
            }
        }
    }
    let next = AtomicUsize::new(0);
    let report = Mutex::new(Report::default());
    std::thread::scope(|scope| {
        for _ in 0..settings.jobs {
            scope.spawn(|| {
                while let Some(case) = cases.get(next.fetch_add(1, Ordering::SeqCst)) {
                    let done = attempt(settings, &folder, &library, case);
                    let mut report = report.lock().unwrap();
                    report.calls += 1;
                    match done {
                        Ok(seen) => *report.answers.entry(seen.answer).or_default() += 1,
                        Err(problem) => report.failures.push(format!(
                            "{problem} (new store: {}, {}{}, call {})",
                            case.new,
                            case.way,
                            if case.stay { " from then on" } else { "" },
                            case.at,
                        )),
                    }
                }
            });
        }
    });
    Ok(report.into_inner().unwrap())
}

/// What one child did.
struct Seen {
    calls: u32,
    /// The calls that made the file grow, if none was to fail.
    growing: Vec<u32>,
    /// What the store answered.
    answer: String,
}

/// Runs one child, and checks what it left.
fn attempt(
    settings: &Settings,
    folder: &Path,
    library: &Path,
    case: &Case,
) -> Result<Seen, String> {
    let text = |error: std::io::Error| error.to_string();
    let name = format!("{}-{}-{}-{}", case.new, case.way, case.stay, case.at);
    let store = folder.join(name);
    let (until, before) = if case.new {
        (COMMITS, 0)
    } else {
        copy_folder(&folder.join("killed"), &store).map_err(text)?;
        (BEFORE + COMMITS, BEFORE)
    };
    let mut child = Command::new(&settings.program);
    child.arg("attempt");
    child.arg(&store).arg(settings.seed.to_string());
    child.args([&until.to_string(), "stay"]);
    child.env("LD_PRELOAD", library);
    child.env("MANJO_FAIL_IN", &store);
    child.env("MANJO_FAIL_AT", case.at.to_string());
    child.env("MANJO_FAIL_HOW", case.way);
    child.env("MANJO_FAIL_END", space(&store));
    if case.stay {
        child.env("MANJO_FAIL_STAY", "1");
    }
    child.stdin(Stdio::null());
    child.stdout(Stdio::piped()).stderr(Stdio::piped());
    let child = child.spawn().map_err(text)?;
    let ended = child.wait_with_output().map_err(text)?;
    let said = String::from_utf8_lossy(&ended.stdout).into_owned();
    let errors = String::from_utf8_lossy(&ended.stderr).into_owned();
    if !ended.status.success() {
        return Err(format!(
            "the child ended with {}: {errors}{said}",
            ended.status
        ));
    }
    let after = |word: &str| {
        let mut lines = errors.lines();
        lines.find_map(|line| line.strip_prefix(word)).unwrap_or("")
    };
    let calls = after("calls ").parse().unwrap_or(0);
    let growing = errors
        .lines()
        .filter_map(|line| line.strip_prefix("grows ")?.parse().ok());
    let growing = growing.collect();
    // `<reported> <perhaps one more> <answer>`
    let mut words = said.trim().splitn(3, ' ');
    let mut word = || words.next().unwrap_or("");
    let reported = word()
        .parse::<u64>()
        .map_err(|_| format!("it said {said}"))?;
    // A store that did not open says nothing about what is in it.
    let reported = reported.max(before);
    let perhaps = word() == "true";
    let mut answer = format!("{:6} {:5}: {}", after("failed "), case.way, word());
    let place = |start: &str| errors.lines().position(|line| line.starts_with(start));
    let closing = place(CLOSING).is_some() && place("failed ") > place(CLOSING);
    if closing {
        answer += ", the failure came while closing";
    } else if case.way == "short" && !case.stay && answer.ends_with("no error") {
        // A short write is no failure if the rest follows.
        answer += ", the rest was written";
    } else if case.at > 0 && answer.ends_with("no error") {
        return Err(format!("a failure was not reported; {answer}"));
    }

    let now = patiently(|| {
        let seed = settings.seed;
        check(&store, seed, Work::Plain, State::default(), reported)
    });
    let now = now.map_err(|problem| format!("{problem}; {answer}"))?;
    if now.commits > reported && !perhaps {
        return Err(format!(
            "commit {} was refused, and it is there; {answer}",
            now.commits
        ));
    }
    std::fs::remove_dir_all(&store).map_err(text)?;
    let _ = std::fs::remove_file(space(&store));
    Ok(Seen {
        calls,
        growing,
        answer,
    })
}

/// The file whose existence means that the disk works again.
fn space(store: &Path) -> PathBuf {
    store.with_extension("space")
}

/// What the child does: commits up to `until`, and a close look at the store
/// after an error. Prints the last commit reported, whether one more may have
/// happened, and what the store answered.
///
/// # Errors
///
/// When the store does what it must not.
pub fn child(folder: &Path, seed: u64, until: u64, die: bool) -> Result<(), String> {
    let free = || std::fs::write(space(folder), "").map_err(|error| error.to_string());
    let mut opened = open(folder);
    let mut first = None;
    if opened.as_ref().err() == Some(&Error::Full) {
        first = Some("opening: full");
        free()?;
        opened = open(folder);
        if let Err(error) = &opened {
            return Err(format!("there is space, and it does not open: {error}"));
        }
    }
    match opened {
        Ok(store) => println!("{}", look(store, seed, until, die, first, &free)?),
        Err(error) => println!("0 false opening: {}", kind(&error)),
    }
    Ok(())
}

fn look<S: Store>(
    store: S,
    seed: u64,
    until: u64,
    die: bool,
    first: Option<&str>,
    free: &dyn Fn() -> Result<(), String>,
) -> Result<String, String> {
    let said = watch(&store, seed, until, die, first, free);
    // What fails from here on has no one left to tell.
    eprintln!("{CLOSING}");
    said
}

fn watch<S: Store>(
    store: &S,
    seed: u64,
    until: u64,
    die: bool,
    first: Option<&str>,
    free: &dyn Fn() -> Result<(), String>,
) -> Result<String, String> {
    let mut answers: Vec<String> = first.iter().map(|&first| first.to_owned()).collect();
    // A failure that is not final may be followed by a few more.
    for _ in 0..4 {
        let failed = commits(store, seed, Mode::Honest, Some(until), &mut |_| Ok(()));
        let Err(failure) = failed else {
            if die {
                std::process::abort();
            }
            let answer = match answers.is_empty() {
                true => "no error".to_owned(),
                false => format!("{}, then all went well", answers.join(", ")),
            };
            return Ok(format!("{until} false {answer}"));
        };
        let n = failure.at;
        let (error, last) = (failure.error, n - 1);
        // Whatever happened, a reader sees the last commit, or nothing.
        let read = match store.read() {
            Err(_) => "reads refused",
            Ok(read) => match same(&read, &State::after(seed, last)) {
                Ok(()) => "reads go on",
                Err(problem) if problem.contains("half-done") => {
                    return Err(format!("after {error}, a reader sees: {problem}"));
                }
                Err(_) => "reads fail",
            },
        };
        answers.push(format!("{}, {read}", kind(&error)));
        if error == Error::Full {
            // With space again, all is as if nothing had happened.
            free()?;
            let read = store.read().map_err(|error| error.to_string());
            read.and_then(|read| same(&read, &State::after(seed, last)))
                .map_err(|problem| format!("there is space, and reads fail: {problem}"))?;
            commits(store, seed, Mode::Honest, Some(until), &mut |_| Ok(()))
                .map_err(|failed| format!("there is space, and writes fail: {}", failed.error))?;
            answers.push("then all went well".to_owned());
            return Ok(format!("{until} false {}", answers.join(", ")));
        }
        let uncertain = matches!(error, Error::Uncertain(_));
        if uncertain || error == Error::Reopen {
            // Nothing may be written until the store is opened again.
            let again = store.write(|write| {
                use manjo_graph::store::Write as _;
                write.put(b"again", b"1")
            });
            if again.is_ok() {
                return Err(format!("after {error}, it took another write"));
            }
            return Ok(format!("{last} {uncertain} {}", answers.join(", ")));
        }
        if answers.len() == 4 {
            return Ok(format!("{last} false {}", answers.join(", ")));
        }
    }
    unreachable!("the fourth answer returns")
}

fn kind(error: &Error) -> &'static str {
    match error {
        Error::Size(_) => "size",
        Error::Full => "full",
        Error::Busy => "busy",
        Error::Io(_) => "failed",
        Error::Uncertain(_) => "uncertain",
        Error::Reopen => "stopped",
        Error::Corrupt(_) => "corrupt",
    }
}
