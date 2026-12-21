//! 资源库修订的只读保护（P9）。
//!
//! 链接安装直接指向 `library/revisions/<hex>/content`，所以保护落在文件系统权限上：
//! 经链接改写、新增、删除、改名都由系统拒绝。修改要走草稿或导入新修订。
//!
//! - macOS/Linux：去掉文件与目录的写权限位。
//! - Windows：文件设只读属性；文件与目录另加一条「拒绝所有人」的权限项，因为只读属性挡不住
//!   在目录里新增或删除文件。权限项不向下继承，也只移除自己加的那一条。
//!
//! 约定：
//! - 从不跟随符号链接或目录联接；有其他硬链接的文件不处理，以免改到修订之外的同一份文件。
//! - `content` 目录自身最后处理：它已受保护就代表整棵树都处理过，中断后可据此续做。
//! - 保护失败（例如 exFAT 不支持）不影响入库与使用，由 `library-show` 如实报告，下次启动重试；
//!   指纹校验始终兜底。

use crate::{
    error::{AppError, AppResult},
    legacy_migration::LegacyLocations,
    library::fail_point,
};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

/// 恢复修订时暂存旧内容的目录名前缀；与 `content` 同级。
pub(crate) const OLD_CONTENT_PREFIX: &str = ".content-old-";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Node {
    /// `content` 目录自身：允许被整体改名（恢复、清理要用），其余同普通目录。
    Root,
    Dir,
    File,
}

/// 给一个修订目录（含 `content` 与 `revision.json`）加保护；可重复调用。
pub(crate) fn protect_revision(revision_dir: &Path) -> AppResult<()> {
    fail_point("revision-guard:protect")?;
    if !is_real_dir(revision_dir) {
        return Err(AppError::Message(format!(
            "不是普通目录，未加保护：{}",
            revision_dir.display()
        )));
    }
    let manifest = revision_dir.join("revision.json");
    let mut first_error = None;
    if is_real_file(&manifest) {
        keep_first(&mut first_error, lock_node(&manifest, Node::File));
    }
    let content = revision_dir.join("content");
    if !is_real_dir(&content) {
        return Err(AppError::Message(format!(
            "不是普通目录，未加保护：{}",
            content.display()
        )));
    }
    lock_children(&content, &mut first_error);
    if first_error.is_none() {
        keep_first(&mut first_error, lock_node(&content, Node::Root));
    }
    match first_error {
        None => Ok(()),
        Some(error) => Err(AppError::Message(format!(
            "修订只读保护未完成（{}）：{error}",
            revision_dir.display()
        ))),
    }
}

/// 逐项核对整个修订是否都受保护；任何一项没有（含硬链接文件）都返回 false。
pub(crate) fn is_fully_protected(revision_dir: &Path) -> bool {
    fn tree_locked(dir: &Path, node: Node) -> io::Result<bool> {
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            let meta = fs::symlink_metadata(&path)?;
            let locked = if meta.is_dir() {
                tree_locked(&path, Node::Dir)?
            } else if meta.is_file() {
                node_locked(&path, Node::File)?
            } else {
                true
            };
            if !locked {
                return Ok(false);
            }
        }
        node_locked(dir, node)
    }
    let content = revision_dir.join("content");
    is_real_dir(revision_dir)
        && is_real_dir(&content)
        && node_locked(&revision_dir.join("revision.json"), Node::File).unwrap_or(false)
        && tree_locked(&content, Node::Root).unwrap_or(false)
}

/// 解除目录树的保护，只用于随后删除或交给用户处置的内容；尽力而为，不跟随链接。
pub(crate) fn unprotect_tree(path: &Path) {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return;
    };
    if meta.is_dir() {
        // 先放开目录自身，才能处理里面的条目。
        let _ = with_node(path, Node::Dir, sys::unlock);
        for entry in fs::read_dir(path).into_iter().flatten().flatten() {
            unprotect_tree(&entry.path());
        }
    } else if meta.is_file() {
        let _ = with_node(path, Node::File, sys::unlock);
    }
}

/// 删除可能含受保护修订的目录树；`path` 自身是链接时只删链接。
pub(crate) fn remove_tree(path: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        // Windows 的目录联接、目录符号链接要用 remove_dir 删除。
        return fs::remove_file(path).or_else(|error| fs::remove_dir(path).map_err(|_| error));
    }
    unprotect_tree(path);
    fs::remove_dir_all(path)
}

/// 每次启动调用：给还没有保护的旧有修订补上保护，并收拾恢复中途退出留下的目录。
/// 正常情况下每个修订只核对一个目录；只改权限，不改内容；失败不影响启动。
pub(crate) fn protect_existing_revisions(loc: &LegacyLocations) {
    let revisions = loc.data_dir.join("library").join("revisions");
    let pending: Vec<PathBuf> = fs::read_dir(&revisions)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| is_revision_name(&entry.file_name().to_string_lossy()))
        .map(|entry| entry.path())
        .filter(|dir| is_real_dir(dir) && needs_attention(dir))
        .collect();
    if pending.is_empty() || !crate::library_install::contained_in_isolation(&revisions) {
        return;
    }
    // 同步、清理与恢复进行中时不抢：下次启动再补。
    let Ok(Some(_lock)) = crate::library_sync::try_lock_library_sync(loc) else {
        return;
    };
    for dir in pending {
        recover_interrupted_restore(&dir);
        let _ = protect_revision(&dir);
    }
}

fn needs_attention(revision_dir: &Path) -> bool {
    !old_contents(revision_dir).is_empty()
        || (is_real_dir(&revision_dir.join("content"))
            && !node_locked(&revision_dir.join("content"), Node::Root).unwrap_or(false))
}

fn old_contents(revision_dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(revision_dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(OLD_CONTENT_PREFIX)
        })
        .map(|entry| entry.path())
        .collect()
}

/// 恢复分两步改名：旧内容移开、新内容换上。停在中间时把旧内容放回；已经换上则删除旧内容。
fn recover_interrupted_restore(revision_dir: &Path) {
    let content = revision_dir.join("content");
    for old in old_contents(revision_dir) {
        if fs::symlink_metadata(&content).is_err() {
            let _ = fs::rename(&old, &content);
        } else {
            let _ = remove_tree(&old);
        }
    }
}

fn is_revision_name(name: &str) -> bool {
    name.len() == 64 && name.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn is_real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir())
}

fn is_real_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file())
}

fn keep_first(first: &mut Option<io::Error>, result: io::Result<()>) {
    if let Err(error) = result {
        first.get_or_insert(error);
    }
}

/// 自底向上加保护；单项失败不影响其余项。
fn lock_children(dir: &Path, first_error: &mut Option<io::Error>) {
    let entries = match fs::read_dir(dir).and_then(Iterator::collect::<io::Result<Vec<_>>>) {
        Ok(entries) => entries,
        Err(error) => return keep_first(first_error, Err(error)),
    };
    for entry in entries {
        let path = entry.path();
        let result = fs::symlink_metadata(&path).and_then(|meta| {
            if meta.is_dir() {
                lock_children(&path, first_error);
                lock_node(&path, Node::Dir)
            } else if meta.is_file() {
                lock_node(&path, Node::File)
            } else {
                // 链接自身由所在目录保护；另一端不归资源库管。
                Ok(())
            }
        });
        keep_first(first_error, result);
        if let Err(error) = fail_point("revision-guard:partial") {
            keep_first(first_error, Err(io::Error::other(error.to_string())));
            return;
        }
    }
}

fn lock_node(path: &Path, node: Node) -> io::Result<()> {
    with_node(path, node, |file, node| {
        if node == Node::File && sys::link_count(file)? > 1 {
            return Ok(());
        }
        sys::lock(file, node)
    })
}

fn node_locked(path: &Path, node: Node) -> io::Result<bool> {
    let file = sys::open(path, false)?;
    checked(&file, node)?;
    sys::is_locked(&file, node)
}

fn with_node(
    path: &Path,
    node: Node,
    action: impl FnOnce(&fs::File, Node) -> io::Result<()>,
) -> io::Result<()> {
    let file = sys::open(path, true)?;
    checked(&file, node)?;
    action(&file, node)
}

/// 打开时不跟随链接；再按句柄核对类型，防止检查与打开之间被换成链接。
fn checked(file: &fs::File, node: Node) -> io::Result<()> {
    let meta = file.metadata()?;
    let expected = if node == Node::File {
        meta.is_file()
    } else {
        meta.is_dir()
    };
    if expected {
        Ok(())
    } else {
        Err(io::Error::other("类型已变化，未处理"))
    }
}

#[cfg(unix)]
mod sys {
    use super::Node;
    use std::{
        fs, io,
        os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
        path::Path,
    };

    const WRITE_BITS: u32 = 0o222;

    pub(super) fn open(path: &Path, _change: bool) -> io::Result<fs::File> {
        fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
    }

    pub(super) fn link_count(file: &fs::File) -> io::Result<u64> {
        Ok(file.metadata()?.nlink())
    }

    pub(super) fn is_locked(file: &fs::File, _node: Node) -> io::Result<bool> {
        Ok(file.metadata()?.mode() & WRITE_BITS == 0)
    }

    pub(super) fn lock(file: &fs::File, node: Node) -> io::Result<()> {
        let mode = file.metadata()?.mode() & 0o7777;
        if mode & WRITE_BITS != 0 {
            file.set_permissions(fs::Permissions::from_mode(mode & !WRITE_BITS))?;
        }
        // 有些文件系统接受调用但不保存权限位。
        if is_locked(file, node)? {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "文件系统不保存写权限",
            ))
        }
    }

    pub(super) fn unlock(file: &fs::File, node: Node) -> io::Result<()> {
        let meta = file.metadata()?;
        if node == Node::File && meta.nlink() > 1 {
            return Ok(());
        }
        let mode = meta.mode() & 0o7777;
        if mode & 0o200 == 0 {
            file.set_permissions(fs::Permissions::from_mode(mode | 0o200))?;
        }
        Ok(())
    }
}

#[cfg(windows)]
mod sys {
    use super::Node;
    use std::{
        ffi::c_void,
        fs, io, mem,
        os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
        path::Path,
        ptr,
    };
    use windows_sys::Win32::{
        Foundation::ERROR_INSUFFICIENT_BUFFER,
        Security::{
            AddAccessAllowedAce, AddAccessDeniedAce, AddAce, EqualSid, GetAce,
            GetKernelObjectSecurity, GetSecurityDescriptorControl, GetSecurityDescriptorDacl,
            InitializeAcl, InitializeSecurityDescriptor, SetKernelObjectSecurity,
            SetSecurityDescriptorControl, SetSecurityDescriptorDacl, ACCESS_DENIED_ACE, ACL,
            ACL_REVISION, DACL_SECURITY_INFORMATION, SECURITY_DESCRIPTOR, SE_DACL_AUTO_INHERITED,
            SE_DACL_AUTO_INHERIT_REQ, SE_DACL_PROTECTED,
        },
        Storage::FileSystem::{
            GetFileInformationByHandle, GetVolumeInformationByHandleW, BY_HANDLE_FILE_INFORMATION,
            DELETE, FILE_ADD_FILE, FILE_ADD_SUBDIRECTORY, FILE_ALL_ACCESS, FILE_APPEND_DATA,
            FILE_DELETE_CHILD, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
            FILE_WRITE_ATTRIBUTES, FILE_WRITE_DATA, READ_CONTROL, WRITE_DAC,
        },
    };

    const ACCESS_DENIED_ACE_TYPE: u8 = 1;
    const FILE_PERSISTENT_ACLS: u32 = 0x8;
    const SECURITY_DESCRIPTOR_REVISION: u32 = 1;
    /// S-1-1-0（Everyone）。
    const EVERYONE: [u32; 3] = [0x0000_0101, 0x0100_0000, 0];
    /// 一条带 S-1-1-0 的权限项占用的字节数：头 4、掩码 4、SID 12。
    const EVERYONE_ACE_SIZE: usize = 20;

    fn denied(node: Node) -> u32 {
        let dir = FILE_ADD_FILE | FILE_ADD_SUBDIRECTORY | FILE_DELETE_CHILD;
        match node {
            Node::Root => dir,
            Node::Dir => dir | DELETE,
            Node::File => FILE_WRITE_DATA | FILE_APPEND_DATA | DELETE,
        }
    }

    fn everyone() -> *mut c_void {
        EVERYONE.as_ptr().cast_mut().cast()
    }

    fn check(ok: i32) -> io::Result<()> {
        if ok == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    pub(super) fn open(path: &Path, change: bool) -> io::Result<fs::File> {
        let mut access = READ_CONTROL | FILE_READ_ATTRIBUTES;
        if change {
            access |= WRITE_DAC | FILE_WRITE_ATTRIBUTES;
        }
        fs::OpenOptions::new()
            .access_mode(access)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
    }

    pub(super) fn link_count(file: &fs::File) -> io::Result<u64> {
        // SAFETY: 句柄有效，输出结构由系统完整写入。
        unsafe {
            let mut info: BY_HANDLE_FILE_INFORMATION = mem::zeroed();
            check(GetFileInformationByHandle(file.as_raw_handle(), &mut info))?;
            Ok(u64::from(info.nNumberOfLinks))
        }
    }

    pub(super) fn is_locked(file: &fs::File, node: Node) -> io::Result<bool> {
        if node == Node::File && !file.metadata()?.permissions().readonly() {
            return Ok(false);
        }
        Ok(Dacl::read(file)?.has(&[denied(node)]))
    }

    pub(super) fn lock(file: &fs::File, node: Node) -> io::Result<()> {
        if node == Node::File {
            set_readonly(file, true)?;
        }
        if !supports_acl(file)? {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "文件系统不支持访问权限",
            ));
        }
        let dacl = Dacl::read(file)?;
        if dacl.has(&[denied(node)]) {
            return Ok(());
        }
        dacl.write(file, Some(denied(node)))
    }

    pub(super) fn unlock(file: &fs::File, node: Node) -> io::Result<()> {
        // 目录是否为 content 自身在解除时并不重要：两种掩码都认。
        let own = [denied(Node::Root), denied(Node::Dir), denied(Node::File)];
        let dacl = Dacl::read(file)?;
        let had = dacl.has(&own);
        if had {
            dacl.write(file, None)?;
        }
        if node == Node::File && (had || link_count(file)? <= 1) {
            set_readonly(file, false)?;
        }
        Ok(())
    }

    #[allow(clippy::permissions_set_readonly_false)] // Windows 上只是清除只读属性
    fn set_readonly(file: &fs::File, readonly: bool) -> io::Result<()> {
        let mut permissions = file.metadata()?.permissions();
        if permissions.readonly() != readonly {
            permissions.set_readonly(readonly);
            file.set_permissions(permissions)?;
        }
        Ok(())
    }

    fn supports_acl(file: &fs::File) -> io::Result<bool> {
        let mut flags = 0;
        // SAFETY: 不需要的输出参数按文档传空指针与零长度。
        check(unsafe {
            GetVolumeInformationByHandleW(
                file.as_raw_handle(),
                ptr::null_mut(),
                0,
                ptr::null_mut(),
                ptr::null_mut(),
                &mut flags,
                ptr::null_mut(),
                0,
            )
        })?;
        Ok(flags & FILE_PERSISTENT_ACLS != 0)
    }

    /// 一个对象现有的访问权限表。只读写这一个句柄，不向子项传播。
    struct Dacl {
        /// 自相对安全描述符；按 u64 分配以满足对齐。
        descriptor: Vec<u64>,
    }

    impl Dacl {
        fn read(file: &fs::File) -> io::Result<Self> {
            let handle = file.as_raw_handle();
            let mut needed = 0;
            // SAFETY: 第一次只取长度；第二次缓冲区不小于系统要求的长度。
            unsafe {
                if GetKernelObjectSecurity(
                    handle,
                    DACL_SECURITY_INFORMATION,
                    ptr::null_mut(),
                    0,
                    &mut needed,
                ) == 0
                {
                    let error = io::Error::last_os_error();
                    if error.raw_os_error() != Some(ERROR_INSUFFICIENT_BUFFER as i32) {
                        return Err(error);
                    }
                }
                let mut descriptor = vec![0u64; (needed as usize).div_ceil(8).max(1)];
                check(GetKernelObjectSecurity(
                    handle,
                    DACL_SECURITY_INFORMATION,
                    descriptor.as_mut_ptr().cast(),
                    (descriptor.len() * 8) as u32,
                    &mut needed,
                ))?;
                Ok(Self { descriptor })
            }
        }

        fn as_ptr(&self) -> *mut c_void {
            self.descriptor.as_ptr().cast_mut().cast()
        }

        /// 返回空指针表示没有访问权限表：任何人都有全部权限。
        fn acl(&self) -> io::Result<*mut ACL> {
            let (mut present, mut defaulted) = (0, 0);
            let mut acl = ptr::null_mut();
            // SAFETY: 描述符由 read 完整取得，返回的指针落在同一缓冲区内。
            check(unsafe {
                GetSecurityDescriptorDacl(self.as_ptr(), &mut present, &mut acl, &mut defaulted)
            })?;
            Ok(if present == 0 { ptr::null_mut() } else { acl })
        }

        fn entries(&self) -> io::Result<Vec<*mut c_void>> {
            let acl = self.acl()?;
            if acl.is_null() {
                return Ok(Vec::new());
            }
            // SAFETY: acl 指向 descriptor 内的有效权限表，下标不超过 AceCount。
            unsafe {
                (0..u32::from((*acl).AceCount))
                    .map(|index| {
                        let mut entry = ptr::null_mut();
                        check(GetAce(acl, index, &mut entry)).map(|()| entry)
                    })
                    .collect()
            }
        }

        fn has(&self, masks: &[u32]) -> bool {
            self.entries()
                .is_ok_and(|entries| entries.into_iter().any(|entry| is_own(entry, masks)))
        }

        /// 去掉本模块加过的权限项，再按需把新的一条放在最前；其余条目与继承标志不变。
        fn write(&self, file: &fs::File, deny: Option<u32>) -> io::Result<()> {
            let own = [denied(Node::Root), denied(Node::Dir), denied(Node::File)];
            let old = self.acl()?;
            // SAFETY: 新表按「旧表大小 + 两条固定大小的权限项」分配；写入函数都会检查剩余空间；
            // 描述符引用的新表在调用结束前一直有效。
            unsafe {
                let (old_size, revision) = if old.is_null() {
                    (mem::size_of::<ACL>(), ACL_REVISION)
                } else {
                    let revision = u32::from((*old).AclRevision).max(ACL_REVISION);
                    (usize::from((*old).AclSize), revision)
                };
                let size = (old_size + 2 * EVERYONE_ACE_SIZE).next_multiple_of(4);
                if size > usize::from(u16::MAX) {
                    return Err(io::Error::other("访问权限表过大"));
                }
                let mut buffer = vec![0u64; size.div_ceil(8)];
                let acl: *mut ACL = buffer.as_mut_ptr().cast();
                check(InitializeAcl(acl, size as u32, revision))?;
                if let Some(mask) = deny {
                    check(AddAccessDeniedAce(acl, revision, mask, everyone()))?;
                }
                if old.is_null() {
                    check(AddAccessAllowedAce(
                        acl,
                        revision,
                        FILE_ALL_ACCESS,
                        everyone(),
                    ))?;
                }
                for entry in self.entries()? {
                    if !is_own(entry, &own) {
                        let length = (*entry.cast::<ACCESS_DENIED_ACE>()).Header.AceSize;
                        check(AddAce(acl, revision, u32::MAX, entry, u32::from(length)))?;
                    }
                }

                let mut descriptor: SECURITY_DESCRIPTOR = mem::zeroed();
                let descriptor: *mut c_void = ptr::addr_of_mut!(descriptor).cast();
                check(InitializeSecurityDescriptor(
                    descriptor,
                    SECURITY_DESCRIPTOR_REVISION,
                ))?;
                check(SetSecurityDescriptorDacl(descriptor, 1, acl, 0))?;
                // 保留「自动继承」标志，否则以后上级目录改权限时这里的行为会变。
                let (mut control, mut ignored) = (0, 0);
                check(GetSecurityDescriptorControl(
                    self.as_ptr(),
                    &mut control,
                    &mut ignored,
                ))?;
                let mut keep = control & (SE_DACL_AUTO_INHERITED | SE_DACL_PROTECTED);
                if keep & SE_DACL_AUTO_INHERITED != 0 {
                    keep |= SE_DACL_AUTO_INHERIT_REQ;
                }
                check(SetSecurityDescriptorControl(
                    descriptor,
                    SE_DACL_AUTO_INHERITED | SE_DACL_PROTECTED | SE_DACL_AUTO_INHERIT_REQ,
                    keep,
                ))?;
                check(SetKernelObjectSecurity(
                    file.as_raw_handle(),
                    DACL_SECURITY_INFORMATION,
                    descriptor,
                ))
            }
        }
    }

    /// 只认本模块加的权限项：非继承、拒绝、S-1-1-0、掩码完全一致。
    fn is_own(entry: *mut c_void, masks: &[u32]) -> bool {
        // SAFETY: entry 来自 GetAce；先核对类型再按对应结构读取。
        unsafe {
            let entry = entry.cast::<ACCESS_DENIED_ACE>();
            (*entry).Header.AceType == ACCESS_DENIED_ACE_TYPE
                && (*entry).Header.AceFlags == 0
                && masks.contains(&(*entry).Mask)
                && EqualSid(ptr::addr_of_mut!((*entry).SidStart).cast(), everyone()) != 0
        }
    }
}

#[cfg(not(any(unix, windows)))]
mod sys {
    use super::Node;
    use std::{fs, io, path::Path};

    pub(super) fn open(path: &Path, _change: bool) -> io::Result<fs::File> {
        fs::File::open(path)
    }
    pub(super) fn link_count(_file: &fs::File) -> io::Result<u64> {
        Ok(1)
    }
    pub(super) fn is_locked(_file: &fs::File, _node: Node) -> io::Result<bool> {
        Ok(false)
    }
    pub(super) fn lock(_file: &fs::File, _node: Node) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    pub(super) fn unlock(_file: &fs::File, _node: Node) -> io::Result<()> {
        Ok(())
    }
}
