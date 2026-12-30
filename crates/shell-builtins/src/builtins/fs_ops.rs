use std::fs::{self, File, FileTimes, Metadata};
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use nix::fcntl::OFlag;
use shell_core::value::{Code, StructuredDiagnostic};
use shell_core::{Place, Removal, Session};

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

pub(super) fn writable(session: &mut Session, path: &Path) -> Option<Place> {
    match session.gate().and_then(|gate| gate.at(path)) {
        Ok(place) => Some(place),
        Err(diag) => {
            session.report(diag);
            None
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
    } else if session.protected_root.as_ref() == Some(&real) {
        Some("the workspace root")
    } else {
        None
    }
}

pub(super) struct Remover<'a> {
    session: &'a mut Session,
    code: Code,
    verbose: bool,
    force: bool,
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
            force: false,
            out,
        }
    }

    pub(super) fn force(mut self, force: bool) -> Self {
        self.force = force;
        self
    }

    fn fail_io(&mut self, label: &str, err: &io::Error) -> bool {
        if self.force && err.kind() == io::ErrorKind::NotADirectory {
            return true;
        }
        fail_io(
            self.session,
            self.code,
            format!("cannot remove '{label}'"),
            err,
        )
    }

    pub(super) fn remove(
        &mut self,
        place: &Place,
        path: &Path,
        label: &str,
        recursive: bool,
    ) -> bool {
        let is_dir = place.metadata(false).is_ok_and(|m| m.is_dir());
        if is_dir && recursive {
            return self.remove_tree(place, path, label);
        }
        let removed = if is_dir {
            place.rmdir()
        } else {
            place.unlink()
        };
        match removed {
            Ok(()) => {
                self.removed(path, label, is_dir);
                true
            }
            Err(e) => self.fail_io(label, &e),
        }
    }

    fn removed(&mut self, path: &Path, label: &str, dir: bool) {
        self.session
            .record_mutation(path.to_string_lossy().to_string());
        if self.verbose {
            let noun = if dir { " directory" } else { "" };
            self.out
                .extend_from_slice(format!("removed{noun} '{label}'\n").as_bytes());
        }
    }

    fn remove_tree(&mut self, place: &Place, top: &Path, label: &str) -> bool {
        let label_of = |path: &Path| {
            path.strip_prefix(top).map_or_else(
                |_| label.to_string(),
                |rest| {
                    rest.components().fold(label.to_string(), |acc, part| {
                        child_label(&acc, &part.as_os_str().to_string_lossy())
                    })
                },
            )
        };
        let mut failures = Vec::new();
        let mut removals = Vec::new();
        let ok = place.remove_tree(top, &mut |event| match event {
            Removal::Removed { path, dir } => removals.push((path.to_path_buf(), dir)),
            Removal::Failed { path, error } => failures.push((path.to_path_buf(), error)),
        });
        for (path, dir) in removals {
            self.removed(&path, &label_of(&path), dir);
        }
        for (path, error) in failures {
            self.fail_io(&label_of(&path), &error);
        }
        ok
    }
}

pub(super) fn child_label(parent: &str, name: &str) -> String {
    format!("{}/{name}", parent.trim_end_matches('/'))
}

pub(super) fn names_dot_or_dotdot(operand: &str) -> bool {
    matches!(
        operand.trim_end_matches('/').rsplit('/').next(),
        Some("." | "..")
    )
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
    confined: bool,
}

struct Target<'a> {
    path: &'a Path,
    place: &'a Place,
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
        dest: &Target<'_>,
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
            self.leaf(src, dest, (src_label, dest_label), &meta, operand)
        }
    }

    fn dir(
        &mut self,
        src: &Path,
        dest: &Target<'_>,
        (src_label, dest_label): (&str, &str),
        meta: &Metadata,
    ) -> bool {
        if !self.opts.recursive {
            return self.fail(format!(
                "-r not specified; omitting directory '{src_label}'"
            ));
        }
        if self.walking.is_empty() && is_inside(src, dest.path) {
            return self.fail(format!(
                "cannot copy a directory, '{src_label}', into itself, '{dest_label}'"
            ));
        }
        let id = (meta.dev(), meta.ino());
        if self.walking.contains(&id) {
            return self.fail(format!("cannot copy cyclic symbolic link '{src_label}'"));
        }
        match dest.place.metadata(false) {
            Ok(existing) => {
                let dest_dir = existing.is_dir() || dest.place.is_dir();
                if let Some(clash) = kind_clash(true, dest_dir, src_label, dest_label) {
                    return self.fail(clash);
                }
            }
            Err(_) => {
                self.session.record_preimage(dest.path);
                if let Err(e) = dest.place.mkdir(self.session.creation_mode(0o777)) {
                    return self.fail(format!(
                        "cannot create directory '{dest_label}': {}",
                        describe(&e)
                    ));
                }
                self.note(dest.path, src_label, dest_label);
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
            let child_path = dest.path.join(&name);
            let child_place = dest.place.join(&name);
            ok &= self.entry(
                &entry.path(),
                &Target {
                    path: &child_path,
                    place: &child_place,
                },
                (&child_src, &child_dest),
                false,
            );
        }
        self.walking.pop();
        if self.opts.preserve {
            ok &= self.preserve_dir(dest.place, dest_label, meta);
        }
        ok
    }

    fn leaf(
        &mut self,
        src: &Path,
        dest: &Target<'_>,
        (src_label, dest_label): (&str, &str),
        meta: &Metadata,
        operand: bool,
    ) -> bool {
        let dest_meta = dest.place.metadata(false).ok();
        if let Some(existing) = &dest_meta {
            if let Some(clash) = kind_clash(false, existing.is_dir(), src_label, dest_label) {
                return self.fail(clash);
            }
            if same_file(src, dest.path, !meta.file_type().is_symlink()) {
                return self.fail(format!(
                    "'{src_label}' and '{dest_label}' are the same file"
                ));
            }
            if self.opts.overwrite == Overwrite::Skip {
                return true;
            }
        }
        self.session.record_preimage(dest.path);
        let symlinked = meta.file_type().is_symlink();
        let copied = if symlinked {
            copy_symlink(src, dest.place, dest_meta.is_some()).map(|()| None)
        } else {
            let flags = if self.confined && !operand {
                OFlag::O_NOFOLLOW
            } else {
                OFlag::empty()
            };
            copy_regular(
                src,
                dest.place,
                self.opts.overwrite == Overwrite::Force && dest_meta.is_some(),
                self.session.umask,
                flags,
            )
            .map(Some)
        };
        let written = match copied {
            Ok(written) => written,
            Err(e) => {
                return self.fail(format!(
                    "cannot copy '{src_label}' to '{dest_label}': {}",
                    describe(&e)
                ));
            }
        };
        self.note(dest.path, src_label, dest_label);
        match written {
            Some(file) if self.opts.preserve => self.preserve_file(&file, dest_label, meta),
            _ => true,
        }
    }

    fn preserve_file(&mut self, file: &File, dest_label: &str, meta: &Metadata) -> bool {
        let result = file
            .set_permissions(meta.permissions())
            .and_then(|()| file.set_times(file_times(meta)));
        self.preserved(result, dest_label)
    }

    fn preserve_dir(&mut self, place: &Place, dest_label: &str, meta: &Metadata) -> bool {
        let times = (meta.accessed(), meta.modified());
        let result = place
            .chmod(meta.mode() & 0o7777)
            .and_then(|()| match times {
                (Ok(accessed), Ok(modified)) => place.set_times(accessed, modified),
                _ => Ok(()),
            });
        self.preserved(result, dest_label)
    }

    fn preserved(&mut self, result: io::Result<()>, dest_label: &str) -> bool {
        match result {
            Ok(()) => true,
            Err(e) => self.fail(format!(
                "failed to preserve attributes for '{dest_label}': {}",
                describe(&e)
            )),
        }
    }
}

fn file_times(meta: &Metadata) -> FileTimes {
    let mut times = FileTimes::new();
    if let Ok(modified) = meta.modified() {
        times = times.set_modified(modified);
    }
    if let Ok(accessed) = meta.accessed() {
        times = times.set_accessed(accessed);
    }
    times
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
    let gate = match session.gate() {
        Ok(gate) => gate,
        Err(diag) => {
            session.report(diag);
            return false;
        }
    };
    let place = match gate.at(dest) {
        Ok(place) => place,
        Err(diag) => {
            session.report(diag);
            return false;
        }
    };
    let mut ctx = Copy {
        session,
        out,
        code,
        opts,
        walking: Vec::new(),
        confined: gate.is_confined(),
    };
    let target = Target {
        path: dest,
        place: &place,
    };
    ctx.entry(src, &target, labels, true)
}

fn copy_symlink(src: &Path, dest: &Place, replace: bool) -> io::Result<()> {
    let target = fs::read_link(src)?;
    if replace {
        dest.unlink()?;
    }
    dest.symlink(&target)
}

fn copy_regular(
    src: &Path,
    dest: &Place,
    force: bool,
    mask: u32,
    extra: OFlag,
) -> io::Result<File> {
    match copy_contents(src, dest, mask, extra) {
        Err(e) if force && e.kind() == io::ErrorKind::PermissionDenied => {
            dest.unlink()?;
            copy_contents(src, dest, mask, extra)
        }
        other => other,
    }
}

fn copy_contents(src: &Path, dest: &Place, mask: u32, extra: OFlag) -> io::Result<File> {
    let mut reader = File::open(src)?;
    let mode = reader.metadata()?.mode() & 0o777 & !mask;
    let flags = OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_TRUNC | extra;
    let mut writer = dest.open(flags, mode)?;
    io::copy(&mut reader, &mut writer)?;
    Ok(writer)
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
                (true, _) if names_dot_or_dotdot(label) => {
                    (target.clone(), child_label(target_label, "."))
                }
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
    // without a final slash, which would look through a link
    let src = src.components().as_path();
    let Some(src_place) = writable(session, src) else {
        return false;
    };
    let Some(dest_place) = writable(session, dest) else {
        return false;
    };
    let src_meta = match src_place.metadata(false) {
        Ok(meta) => meta,
        Err(e) => return fail_io(session, code, format!("cannot stat '{src_label}'"), &e),
    };
    let src_is_dir = src_meta.is_dir();
    if !src_is_dir
        && [src_label, dest_label]
            .iter()
            .any(|name| name.ends_with('/'))
    {
        return fail(
            session,
            code,
            format!("cannot move '{src_label}' to '{dest_label}': Not a directory"),
        );
    }
    let dest_meta = dest_place.metadata(false).ok();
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
    if names_dot_or_dotdot(src_label) {
        return fail(
            session,
            code,
            format!("cannot move '{src_label}' to '{dest_label}': Device or resource busy"),
        );
    }
    session.record_move(src, dest);
    let moved = match src_place.rename_to(&dest_place) {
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
    let Some(place) = writable(session, src) else {
        return false;
    };
    Remover::new(session, code, false, &mut sink).remove(&place, src, src_label, src_is_dir)
}
