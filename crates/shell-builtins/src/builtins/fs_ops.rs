use std::fs::{self, FileTimes, Metadata};
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, symlink};
use std::path::{Path, PathBuf};

use shell_kernel::Session;
use shell_value::{Code, StructuredDiagnostic};

use super::common::resolve_path;

pub(super) fn describe(err: &io::Error) -> String {
    let text = err.to_string();
    let at = text.find(" (os error ").unwrap_or(text.len());
    text[..at].to_string()
}

pub(super) fn fail(session: &mut Session, code: Code, message: String) -> bool {
    session.report(StructuredDiagnostic::new(code, message, None, None));
    false
}

pub(super) fn allow_write(session: &mut Session, path: &Path) -> bool {
    match session.check_write_allowed(path) {
        Ok(()) => true,
        Err(diag) => {
            session.report(diag);
            false
        }
    }
}

pub(super) fn fail_io(session: &mut Session, code: Code, message: String, err: &io::Error) -> bool {
    fail(session, code, format!("{message}: {}", describe(err)))
}

fn is_dir(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|m| m.is_dir())
}

fn same_file(a: &Path, b: &Path, follow: bool) -> bool {
    let stat = |p: &Path| {
        if follow {
            fs::metadata(p)
        } else {
            fs::symlink_metadata(p)
        }
    };
    match (stat(a), stat(b)) {
        (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
        _ => false,
    }
}

fn resolve_future(path: &Path) -> PathBuf {
    let mut missing = Vec::new();
    let mut base = path;
    loop {
        if let Ok(mut real) = base.canonicalize() {
            real.extend(missing.iter().rev());
            return real;
        }
        match (base.file_name(), base.parent()) {
            (Some(name), Some(parent)) => {
                missing.push(name);
                base = parent;
            }
            _ => return path.to_path_buf(),
        }
    }
}

fn is_inside(src: &Path, dest: &Path) -> bool {
    src.canonicalize()
        .is_ok_and(|real_src| resolve_future(dest).starts_with(real_src))
}

pub(super) fn protected_root(session: &Session, path: &Path) -> Option<&'static str> {
    let real = path.canonicalize().ok()?;
    if real.parent().is_none() {
        Some("the filesystem root")
    } else if session
        .isolation
        .as_ref()
        .is_some_and(|isolation| isolation.protected_root == real)
    {
        Some("the workspace root")
    } else {
        None
    }
}

pub(super) struct Remover<'a> {
    session: &'a mut Session,
    code: Code,
    verbose: bool,
    out: &'a mut Vec<u8>,
}

impl<'a> Remover<'a> {
    pub(super) fn new(
        session: &'a mut Session,
        code: Code,
        verbose: bool,
        out: &'a mut Vec<u8>,
    ) -> Self {
        Self {
            session,
            code,
            verbose,
            out,
        }
    }

    fn fail_io(&mut self, label: &str, err: &io::Error) -> bool {
        fail_io(
            self.session,
            self.code,
            format!("cannot remove '{label}'"),
            err,
        )
    }

    pub(super) fn remove(&mut self, path: &Path, label: &str, recursive: bool) -> bool {
        let is_dir = fs::symlink_metadata(path).is_ok_and(|m| m.is_dir());
        if !is_dir || !recursive {
            return self.remove_path(path, label, is_dir);
        }
        let entries = match fs::read_dir(path) {
            Ok(entries) => entries,
            Err(e) => return self.fail_io(label, &e),
        };
        let mut ok = true;
        for entry in entries {
            match entry {
                Ok(entry) => {
                    let child = child_label(label, &entry.file_name().to_string_lossy());
                    ok &= self.remove(&entry.path(), &child, true);
                }
                Err(e) => ok = self.fail_io(label, &e),
            }
        }
        ok && self.remove_path(path, label, true)
    }

    fn remove_path(&mut self, path: &Path, label: &str, dir: bool) -> bool {
        let removed = if dir {
            fs::remove_dir(path)
        } else {
            fs::remove_file(path)
        };
        match removed {
            Ok(()) => {
                self.session
                    .record_mutation(path.to_string_lossy().to_string());
                if self.verbose {
                    let noun = if dir { " directory" } else { "" };
                    self.out
                        .extend_from_slice(format!("removed{noun} '{label}'\n").as_bytes());
                }
                true
            }
            Err(e) => self.fail_io(label, &e),
        }
    }
}

pub(super) fn child_label(parent: &str, name: &str) -> String {
    format!("{}/{name}", parent.trim_end_matches('/'))
}

fn kind_clash(src_dir: bool, dest_dir: bool, src_label: &str, dest_label: &str) -> Option<String> {
    match (src_dir, dest_dir) {
        (false, true) => Some(format!(
            "cannot overwrite directory '{dest_label}' with non-directory"
        )),
        (true, false) => Some(format!(
            "cannot overwrite non-directory '{dest_label}' with directory '{src_label}'"
        )),
        _ => None,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Overwrite {
    Replace,
    Force,
    Skip,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Follow {
    Never,
    Operands,
    All,
}

#[derive(Clone, Copy)]
pub(super) struct CopyOpts {
    pub recursive: bool,
    pub preserve: bool,
    pub verbose: bool,
    pub overwrite: Overwrite,
    pub follow: Follow,
}

impl CopyOpts {
    const MOVE_FALLBACK: Self = Self {
        recursive: true,
        preserve: true,
        verbose: false,
        overwrite: Overwrite::Force,
        follow: Follow::Never,
    };
}

struct Copy<'a> {
    session: &'a mut Session,
    out: &'a mut Vec<u8>,
    code: Code,
    opts: CopyOpts,
    walking: Vec<(u64, u64)>,
}

impl Copy<'_> {
    fn fail(&mut self, message: String) -> bool {
        fail(self.session, self.code, message)
    }

    fn note(&mut self, dest: &Path, src_label: &str, dest_label: &str) {
        self.session
            .record_mutation(dest.to_string_lossy().to_string());
        if self.opts.verbose {
            self.out
                .extend_from_slice(format!("'{src_label}' -> '{dest_label}'\n").as_bytes());
        }
    }

    fn entry(
        &mut self,
        src: &Path,
        dest: &Path,
        (src_label, dest_label): (&str, &str),
        operand: bool,
    ) -> bool {
        let follow = match self.opts.follow {
            Follow::All => true,
            Follow::Operands => operand,
            Follow::Never => false,
        };
        let stat = if follow {
            fs::metadata(src)
        } else {
            fs::symlink_metadata(src)
        };
        let meta = match stat {
            Ok(meta) => meta,
            Err(e) => {
                return self.fail(format!("cannot stat '{src_label}': {}", describe(&e)));
            }
        };
        if meta.is_dir() {
            self.dir(src, dest, (src_label, dest_label), &meta)
        } else {
            self.leaf(src, dest, (src_label, dest_label), &meta)
        }
    }

    fn dir(
        &mut self,
        src: &Path,
        dest: &Path,
        (src_label, dest_label): (&str, &str),
        meta: &Metadata,
    ) -> bool {
        if !self.opts.recursive {
            return self.fail(format!(
                "-r not specified; omitting directory '{src_label}'"
            ));
        }
        if self.walking.is_empty() && is_inside(src, dest) {
            return self.fail(format!(
                "cannot copy a directory, '{src_label}', into itself, '{dest_label}'"
            ));
        }
        let id = (meta.dev(), meta.ino());
        if self.walking.contains(&id) {
            return self.fail(format!("cannot copy cyclic symbolic link '{src_label}'"));
        }
        match fs::symlink_metadata(dest) {
            Ok(existing) => {
                let dest_dir = existing.is_dir() || is_dir(dest);
                if let Some(clash) = kind_clash(true, dest_dir, src_label, dest_label) {
                    return self.fail(clash);
                }
            }
            Err(_) => {
                self.session.record_preimage(dest);
                if let Err(e) = fs::DirBuilder::new()
                    .mode(self.session.creation_mode(0o777))
                    .create(dest)
                {
                    return self.fail(format!(
                        "cannot create directory '{dest_label}': {}",
                        describe(&e)
                    ));
                }
                self.note(dest, src_label, dest_label);
            }
        }
        let entries = match fs::read_dir(src) {
            Ok(entries) => entries,
            Err(e) => {
                return self.fail(format!(
                    "cannot open directory '{src_label}': {}",
                    describe(&e)
                ));
            }
        };
        self.walking.push(id);
        let mut ok = true;
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(e) => {
                    ok = self.fail(format!(
                        "cannot read directory '{src_label}': {}",
                        describe(&e)
                    ));
                    continue;
                }
            };
            let name = entry.file_name();
            let name_text = name.to_string_lossy();
            let child_src = child_label(src_label, &name_text);
            let child_dest = child_label(dest_label, &name_text);
            ok &= self.entry(
                &entry.path(),
                &dest.join(&name),
                (&child_src, &child_dest),
                false,
            );
        }
        self.walking.pop();
        if self.opts.preserve {
            ok &= self.preserve(dest, dest_label, meta);
        }
        ok
    }

    fn leaf(
        &mut self,
        src: &Path,
        dest: &Path,
        (src_label, dest_label): (&str, &str),
        meta: &Metadata,
    ) -> bool {
        let dest_meta = fs::symlink_metadata(dest).ok();
        if let Some(existing) = &dest_meta {
            if let Some(clash) = kind_clash(false, existing.is_dir(), src_label, dest_label) {
                return self.fail(clash);
            }
            if same_file(src, dest, !meta.file_type().is_symlink()) {
                return self.fail(format!(
                    "'{src_label}' and '{dest_label}' are the same file"
                ));
            }
            if self.opts.overwrite == Overwrite::Skip {
                return true;
            }
        }
        self.session.record_preimage(dest);
        let symlinked = meta.file_type().is_symlink();
        let copied = if symlinked {
            copy_symlink(src, dest, dest_meta.is_some())
        } else {
            copy_regular(
                src,
                dest,
                self.opts.overwrite == Overwrite::Force && dest_meta.is_some(),
                self.session.umask,
            )
        };
        if let Err(e) = copied {
            return self.fail(format!(
                "cannot copy '{src_label}' to '{dest_label}': {}",
                describe(&e)
            ));
        }
        self.note(dest, src_label, dest_label);
        if self.opts.preserve && !symlinked {
            return self.preserve(dest, dest_label, meta);
        }
        true
    }

    fn preserve(&mut self, dest: &Path, dest_label: &str, meta: &Metadata) -> bool {
        let result = (|| {
            let mut times = FileTimes::new();
            if let Ok(modified) = meta.modified() {
                times = times.set_modified(modified);
            }
            if let Ok(accessed) = meta.accessed() {
                times = times.set_accessed(accessed);
            }
            fs::set_permissions(dest, meta.permissions())?;
            fs::File::open(dest)?.set_times(times)
        })();
        match result {
            Ok(()) => true,
            Err(e) => self.fail(format!(
                "failed to preserve attributes for '{dest_label}': {}",
                describe(&e)
            )),
        }
    }
}

pub(super) fn copy_operand(
    session: &mut Session,
    code: Code,
    src: &Path,
    dest: &Path,
    labels: (&str, &str),
    opts: CopyOpts,
    out: &mut Vec<u8>,
) -> bool {
    if !allow_write(session, dest) {
        return false;
    }
    let mut ctx = Copy {
        session,
        out,
        code,
        opts,
        walking: Vec::new(),
    };
    ctx.entry(src, dest, labels, true)
}

fn copy_symlink(src: &Path, dest: &Path, replace: bool) -> io::Result<()> {
    let target = fs::read_link(src)?;
    if replace {
        fs::remove_file(dest)?;
    }
    symlink(target, dest)
}

fn copy_regular(src: &Path, dest: &Path, force: bool, mask: u32) -> io::Result<()> {
    match copy_contents(src, dest, mask) {
        Err(e) if force && e.kind() == io::ErrorKind::PermissionDenied => {
            fs::remove_file(dest)?;
            copy_contents(src, dest, mask)
        }
        other => other,
    }
}

fn copy_contents(src: &Path, dest: &Path, mask: u32) -> io::Result<()> {
    let mut reader = fs::File::open(src)?;
    let mode = reader.metadata()?.mode() & 0o777 & !mask;
    let mut writer = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(mode)
        .open(dest)?;
    io::copy(&mut reader, &mut writer).map(drop)
}

pub(super) struct Transfer {
    pub src: PathBuf,
    pub dest: PathBuf,
    pub src_label: String,
    pub dest_label: String,
}

pub(super) fn plan_transfers(
    session: &Session,
    cmd: &str,
    code: Code,
    operands: &[&str],
) -> Result<Vec<Transfer>, StructuredDiagnostic> {
    let usage = format!("usage: {cmd} [OPTION]... SOURCE... DEST");
    let missing =
        |message: String| StructuredDiagnostic::new(Code::Args, message, None, Some(usage.clone()));
    let (target_label, sources) = match operands {
        [] => return Err(missing(format!("{cmd}: missing file operand"))),
        [only] => {
            return Err(missing(format!(
                "{cmd}: missing destination file operand after '{only}'"
            )));
        }
        [sources @ .., target] => (*target, sources),
    };
    let target = resolve_path(session, target_label);
    let into_dir = is_dir(&target);
    if sources.len() > 1 && !into_dir {
        return Err(StructuredDiagnostic::new(
            code,
            format!("target '{target_label}' is not a directory"),
            None,
            None,
        ));
    }
    Ok(sources
        .iter()
        .map(|&label| {
            let src = resolve_path(session, label);
            let (dest, dest_label) = match (into_dir, Path::new(label).file_name()) {
                (true, Some(name)) => (
                    target.join(name),
                    child_label(target_label, &name.to_string_lossy()),
                ),
                _ => (target.clone(), target_label.to_string()),
            };
            Transfer {
                src,
                dest,
                src_label: label.to_string(),
                dest_label,
            }
        })
        .collect())
}

#[derive(Clone, Copy)]
pub(super) struct MoveOpts {
    pub no_clobber: bool,
    pub verbose: bool,
}

pub(super) fn move_operand(
    session: &mut Session,
    code: Code,
    transfer: &Transfer,
    opts: MoveOpts,
    out: &mut Vec<u8>,
) -> bool {
    let Transfer {
        src,
        dest,
        src_label,
        dest_label,
    } = transfer;
    if !allow_write(session, src) || !allow_write(session, dest) {
        return false;
    }
    let src_meta = match fs::symlink_metadata(src) {
        Ok(meta) => meta,
        Err(e) => return fail_io(session, code, format!("cannot stat '{src_label}'"), &e),
    };
    let src_is_dir = src_meta.is_dir();
    let dest_meta = fs::symlink_metadata(dest).ok();
    if let Some(existing) = &dest_meta {
        if same_file(src, dest, false) {
            return fail(
                session,
                code,
                format!("'{src_label}' and '{dest_label}' are the same file"),
            );
        }
        if opts.no_clobber {
            return true;
        }
        if let Some(clash) = kind_clash(src_is_dir, existing.is_dir(), src_label, dest_label) {
            return fail(session, code, clash);
        }
    }
    if src_is_dir && is_inside(src, dest) {
        return fail(
            session,
            code,
            format!("cannot move '{src_label}' to a subdirectory of itself, '{dest_label}'"),
        );
    }
    session.record_tree(src);
    session.record_tree(dest);
    let moved = match fs::rename(src, dest) {
        Err(e) if e.raw_os_error() == Some(nix::libc::EXDEV) => {
            move_across_devices(session, code, transfer, src_is_dir, out)
        }
        Err(e) => {
            return fail_io(
                session,
                code,
                format!("cannot move '{src_label}' to '{dest_label}'"),
                &e,
            );
        }
        Ok(()) => true,
    };
    if moved {
        session.record_mutation(src.to_string_lossy().to_string());
        session.record_mutation(dest.to_string_lossy().to_string());
        if opts.verbose {
            out.extend_from_slice(format!("renamed '{src_label}' -> '{dest_label}'\n").as_bytes());
        }
    }
    moved
}

fn move_across_devices(
    session: &mut Session,
    code: Code,
    transfer: &Transfer,
    src_is_dir: bool,
    out: &mut Vec<u8>,
) -> bool {
    let Transfer {
        src,
        dest,
        src_label,
        dest_label,
    } = transfer;
    if src_is_dir && fs::read_dir(dest).is_ok_and(|mut entries| entries.next().is_some()) {
        return fail(
            session,
            code,
            format!("cannot move '{src_label}' to '{dest_label}': Directory not empty"),
        );
    }
    let opts = CopyOpts::MOVE_FALLBACK;
    if !copy_operand(session, code, src, dest, (src_label, dest_label), opts, out) {
        return false;
    }
    let mut sink = Vec::new();
    Remover::new(session, code, false, &mut sink).remove(src, src_label, src_is_dir)
}
