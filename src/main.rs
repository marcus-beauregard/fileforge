use clap::Parser;
use std::fs;
use std::io;
use std::path::Path;
use std::process::ExitCode;

#[derive(Parser)]
#[command(name = "fileforge", about = "Organize files by extension")]
struct Args {
    /// Directory to organize
    dir: String,
    /// Preview changes without moving anything
    #[arg(long)]
    dry_run: bool,
}

#[derive(Default)]
struct Tally {
    /// Files moved, or that a dry run would move.
    moved: usize,
    /// Files left where they were, for any reason.
    skipped: usize,
    /// Top-level directory entries left untouched.
    ignored_dirs: usize,
    /// Skipped because the move failed, as opposed to a name collision.
    failed: usize,
}

fn main() -> ExitCode {
    let args = Args::parse();
    let dir = Path::new(&args.dir);
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) => {
            eprintln!("error: cannot read {}: {err}", dir.display());
            return ExitCode::FAILURE;
        }
    };

    let mut tally = Tally::default();
    // Finish reading before moving files so new extension folders cannot
    // appear in the ignored count partway through a run.
    let entries: Vec<_> = entries.collect();
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            // One unreadable entry is not a reason to abandon the rest.
            Err(err) => {
                eprintln!("skipped entry in {}: {err}", dir.display());
                tally.skipped += 1;
                tally.failed += 1;
                continue;
            }
        };
        let path = entry.path();
        // fs::metadata follows symlinks, which is the view rename(2) sees, but
        // unlike is_file() it reports an entry that cannot be inspected instead
        // of dropping it from the tally without a word.
        match fs::metadata(&path) {
            Ok(meta) if meta.is_file() => {}
            Ok(meta) if meta.is_dir() => {
                tally.ignored_dirs += 1;
                continue;
            }
            Ok(_) => continue,
            Err(err) => {
                eprintln!(
                    "skipped {}: cannot read its metadata: {err}",
                    path.display()
                );
                tally.skipped += 1;
                tally.failed += 1;
                continue;
            }
        }
        let ext = extension_for(&path);
        match organize(&path, dir, &ext, args.dry_run) {
            Ok(Outcome::Moved) => tally.moved += 1,
            Ok(Outcome::Skipped) => tally.skipped += 1,
            // Name the file and what was being attempted: a bare Os error names
            // neither, which is what made a half-organized folder unexplainable.
            Err(err) => {
                eprintln!("skipped {} -> {ext}/: {err}", path.display());
                tally.skipped += 1;
                tally.failed += 1;
            }
        }
    }

    match tally.ignored_dirs {
        0 => {}
        1 => println!("ignored 1 directory"),
        count => println!("ignored {count} directories"),
    }
    let verb = if args.dry_run {
        "would organize"
    } else {
        "organized"
    };
    println!(
        "{verb} {}, skipped {}",
        plural(tally.moved, "file"),
        tally.skipped
    );

    if tally.failed > 0 {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

enum Outcome {
    Moved,
    Skipped,
}

/// Move one file into its extension folder, or say why it stayed put. Errors
/// come back already carrying the path that failed; the caller only decides
/// whether to keep going (it does).
fn organize(path: &Path, dir: &Path, ext: &str, dry_run: bool) -> io::Result<Outcome> {
    let Some(file_name) = path.file_name() else {
        return Ok(Outcome::Skipped);
    };
    let target = dir.join(ext);
    let destination = target.join(file_name);

    // rename(2) replaces the destination on Unix, so a name collision has to
    // be caught before the call. Checking here means --dry-run reports the
    // same outcome the real run would have.
    let taken = destination_taken(&destination).map_err(|err| {
        io::Error::new(
            err.kind(),
            format!("cannot check {}: {err}", destination.display()),
        )
    })?;
    if taken {
        if dry_run {
            println!(
                "would skip {} -> {ext}/ ({} already exists)",
                path.display(),
                destination.display()
            );
        } else {
            println!(
                "skipped {} -> {ext}/ ({} already exists)",
                path.display(),
                destination.display()
            );
        }
        return Ok(Outcome::Skipped);
    }

    if dry_run {
        println!("would move {} -> {ext}/", path.display());
        return Ok(Outcome::Moved);
    }

    fs::create_dir_all(&target).map_err(|err| {
        io::Error::new(
            err.kind(),
            format!("cannot create {}: {err}", target.display()),
        )
    })?;
    fs::rename(path, &destination).map_err(|err| {
        io::Error::new(
            err.kind(),
            format!("cannot move to {}: {err}", destination.display()),
        )
    })?;
    println!("moved {} -> {ext}/", path.display());
    Ok(Outcome::Moved)
}

/// Archive suffixes that carry two dots. Longest first, so `backup.tar.gz`
/// lands in `tar.gz/` rather than being split into `gz/` next to single-file
/// `.gz` logs. The folder name is still derived from the file name alone.
const COMPOUND_SUFFIXES: [&str; 5] = ["tar.bz2", "tar.zst", "tar.gz", "tar.xz", "tar.z"];

fn extension_for(path: &Path) -> String {
    if let Some(name) = path.file_name() {
        // Lossy rather than to_str: a name whose stem is not valid UTF-8 still
        // ends in an ASCII suffix, and only the suffix has to match. Invalid
        // bytes become U+FFFD, which cannot spell a dot or a letter, so the
        // check below stays as strict as it was.
        let lower = name.to_string_lossy().to_lowercase();
        // The dot before the suffix has to be there: a file literally named
        // ".tar.gz" is a dotfile, not a tarball, and stays in gz/.
        for suffix in COMPOUND_SUFFIXES {
            if lower.len() > suffix.len() + 1
                && lower.ends_with(suffix)
                && lower.as_bytes()[lower.len() - suffix.len() - 1] == b'.'
            {
                return (*suffix).to_string();
            }
        }
    }
    // Path::extension() returns Some("") for a name that ends in a dot
    // ("foo."), and an empty folder name is the directory itself, so the file
    // would collide with its own destination. An empty extension is no
    // extension: it belongs in misc/ next to the extensionless files.
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_lowercase)
        .filter(|ext| !ext.is_empty())
        .unwrap_or_else(|| "misc".to_string())
}

fn plural(count: usize, word: &str) -> String {
    if count == 1 {
        format!("{count} {word}")
    } else {
        format!("{count} {word}s")
    }
}

/// Path::exists follows symlinks, so a dangling link would look absent and the
/// rename would replace it. Metadata on the link itself sees every entry. Only
/// NotFound means the name is free; any other error is reported, not read as a
/// collision the caller would silently swallow.
fn destination_taken(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err),
    }
}
