//! The salt file's and the workspace's access rules on their own, over
//! made-up entries: who may own them, which entries count, and which rights
//! the workspace keeps from others (#2219), in an entry it only passes on
//! too (#2969).

use super::rights::*;
use super::*;

/// A user's SID, S-1-5-21-1001: the test's "own" user.
fn own() -> Sid {
    Sid(vec![1, 2, 0, 0, 0, 0, 0, 5, 21, 0, 0, 0, 0xE9, 0x03, 0, 0])
}

/// Everyone (S-1-1-0).
fn everyone() -> Sid {
    Sid(vec![1, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0])
}

/// The local Users group (S-1-5-32-545).
fn users() -> Sid {
    Sid(vec![1, 2, 0, 0, 0, 0, 0, 5, 32, 0, 0, 0, 0x21, 0x02, 0, 0])
}

/// An entry of `kind` granting or denying `mask` to `sid`.
fn ace(kind: u8, flags: u8, mask: u32, sid: Sid) -> Ace {
    Ace {
        kind,
        flags,
        mask: Some(mask),
        sid: Some(sid),
    }
}

/// An allow entry of `mask` for `sid`.
fn allow(mask: u32, sid: Sid) -> Ace {
    ace(ACCESS_ALLOWED, 0, mask, sid)
}

/// An entry of a kind with another layout: a callback entry, say.
fn unknown() -> Ace {
    Ace {
        kind: 9,
        flags: 0,
        mask: None,
        sid: None,
    }
}

/// The owner, SYSTEM and Administrators may hold the workspace; nobody
/// else may own it.
#[test]
fn the_workspace_owner_must_be_trusted() {
    let list = [allow(GENERIC_ALL, own())];
    private_dir(&own(), &list, &own()).unwrap();
    private_dir(&Sid(SYSTEM.to_vec()), &list, &own()).unwrap();
    private_dir(&Sid(ADMINISTRATORS.to_vec()), &list, &own()).unwrap();
    let error = private_dir(&users(), &list, &own()).unwrap_err();
    assert!(error.contains("owned by Users (S-1-5-32-545)"), "{error}");
}

/// Reading, writing alone, or any right in the forbidden set is refused
/// for another user; rights outside it and deny entries are not.
#[test]
fn the_workspace_keeps_others_from_reading_and_changing_it() {
    let check = |entry: Ace| private_dir(&own(), &[allow(GENERIC_ALL, own()), entry], &own());
    for mask in [
        GENERIC_READ,
        GENERIC_WRITE,
        LIST,
        ADD_FILE,
        ADD_SUBDIRECTORY,
        DELETE_CHILD,
        DELETE,
        WRITE_DAC,
        WRITE_OWNER,
    ] {
        let error = check(allow(mask, users())).unwrap_err();
        assert!(error.contains("Users (S-1-5-32-545)"), "{mask:#x}: {error}");
    }
    // Traversing and reading attributes give nothing away.
    check(allow(0x20 | 0x80 | 0x0010_0000, everyone())).unwrap();
    check(ace(ACCESS_DENIED, 0, GENERIC_ALL, everyone())).unwrap();
    check(allow(GENERIC_ALL, Sid(SYSTEM.to_vec()))).unwrap();
    check(allow(GENERIC_ALL, Sid(ADMINISTRATORS.to_vec()))).unwrap();
    let error = check(unknown()).unwrap_err();
    assert!(error.contains("an entry of kind 9"), "{error}");
}

/// An entry that only passes to what is made in the workspace is refused
/// when it would let another user read or change that (#2969), right by
/// right, the creator's group included: the ledger, the audit log and the
/// plan's count take it, and a handle to read is enough to lock them.
/// `0x1301BF` is what a drive's root passes Authenticated Users (modify),
/// and `0x1200A9` what it passes Users (read and execute). What it denies,
/// what it grants whoever made the file, and rights that open nothing
/// (traverse, read attributes, read control, synchronize) are not.
#[test]
fn a_grant_to_new_files_may_not_let_others_open_them() {
    const OBJECT_AND_CONTAINER: u8 = 0x3;
    let creator_owner = || Sid(CREATOR_OWNER.to_vec());
    let creator_group = || Sid(vec![1, 1, 0, 0, 0, 0, 0, 3, 1, 0, 0, 0]);
    let passed = |kind, mask, sid| ace(kind, INHERIT_ONLY | OBJECT_AND_CONTAINER, mask, sid);
    let check = |entry: Ace| private_dir(&own(), &[allow(GENERIC_ALL, own()), entry], &own());
    for mask in [
        LIST,
        ADD_FILE,
        ADD_SUBDIRECTORY,
        WRITE_EA,
        DELETE_CHILD,
        WRITE_ATTRIBUTES,
        DELETE,
        WRITE_DAC,
        WRITE_OWNER,
        GENERIC_READ,
        GENERIC_WRITE,
        GENERIC_ALL,
        0x0013_01BF,
        0x0012_00A9,
    ] {
        let error = check(passed(ACCESS_ALLOWED, mask, users())).unwrap_err();
        assert!(
            error.contains("lets Users (S-1-5-32-545) read or change what is made in it"),
            "{mask:#x}: {error}"
        );
        check(passed(ACCESS_DENIED, mask, users())).unwrap();
        for sid in [
            own(),
            Sid(SYSTEM.to_vec()),
            Sid(ADMINISTRATORS.to_vec()),
            creator_owner(),
            Sid(OWNER_RIGHTS.to_vec()),
        ] {
            check(passed(ACCESS_ALLOWED, mask, sid)).unwrap();
        }
    }
    let error = check(passed(ACCESS_ALLOWED, GENERIC_WRITE, creator_group())).unwrap_err();
    assert!(error.contains("CREATOR GROUP (S-1-3-1)"), "{error}");
    check(passed(ACCESS_ALLOWED, 0x0012_00A0, everyone())).unwrap();
    // A kind not read, passed on, is taken as a grant; so is CREATOR OWNER
    // on the directory itself, which names nobody there.
    let unread = Ace {
        flags: INHERIT_ONLY,
        ..unknown()
    };
    let error = check(unread).unwrap_err();
    assert!(error.contains("an entry of kind 9"), "{error}");
    check(allow(GENERIC_ALL, creator_owner())).unwrap_err();
}

/// The list a directory made by Python's `os.mkdir(path, 0o700)` holds, and
/// passes to its subdirectories as direct entries: SYSTEM, Administrators
/// and OWNER RIGHTS, each with full access, on it and on what is made in it
/// (#3123). OWNER RIGHTS there grants the owner, so the list is accepted
/// under each owner the check trusts, and a stranger's ownership is still
/// refused, the entry or not.
#[test]
fn owner_rights_on_the_workspace_is_its_owner() {
    const OBJECT_AND_CONTAINER: u8 = 0x3;
    let full = |sid: Sid| ace(ACCESS_ALLOWED, OBJECT_AND_CONTAINER, 0x001F_01FF, sid);
    let python = |more: Option<Sid>| {
        let mut list = vec![
            full(Sid(SYSTEM.to_vec())),
            full(Sid(ADMINISTRATORS.to_vec())),
            full(Sid(OWNER_RIGHTS.to_vec())),
        ];
        list.extend(more.map(full));
        list
    };
    for owner in [own(), Sid(SYSTEM.to_vec()), Sid(ADMINISTRATORS.to_vec())] {
        private_dir(&owner, &python(None), &own()).unwrap();
    }
    let error = private_dir(&users(), &python(None), &own()).unwrap_err();
    assert!(error.contains("owned by Users (S-1-5-32-545)"), "{error}");
    // Another user's entry beside it is refused as before.
    let error = private_dir(&own(), &python(Some(users())), &own()).unwrap_err();
    assert!(error.contains("lets Users (S-1-5-32-545) list"), "{error}");
}

/// The salt file must be the user's own, and may grant only the user,
/// SYSTEM and Administrators, as the workspace; any other grant, of any
/// right, or an entry of a kind not read is refused.
#[test]
fn the_salt_file_admits_only_trusted_entries() {
    let mine = allow(GENERIC_ALL, own());
    private_file(&own(), &[mine], &own()).unwrap();
    let error = private_file(&users(), &[allow(GENERIC_ALL, own())], &own()).unwrap_err();
    assert!(error.contains("owned by Users"), "{error}");
    let trusted = [
        allow(GENERIC_ALL, own()),
        allow(GENERIC_ALL, Sid(SYSTEM.to_vec())),
        allow(GENERIC_ALL, Sid(ADMINISTRATORS.to_vec())),
        ace(ACCESS_DENIED, 0, GENERIC_ALL, everyone()),
    ];
    private_file(&own(), &trusted, &own()).unwrap();
    for entry in [
        allow(0x0010_0000, everyone()),
        allow(GENERIC_READ, users()),
        unknown(),
    ] {
        let list = [allow(GENERIC_ALL, own()), entry];
        assert!(private_file(&own(), &list, &own()).is_err(), "{list:?}");
    }
}

/// Well-known SIDs are named in messages, others shown as they are.
#[test]
fn well_known_sids_are_named() {
    assert_eq!(shown(&everyone()), "Everyone (S-1-1-0)");
    assert_eq!(shown(&Sid(SYSTEM.to_vec())), "SYSTEM (S-1-5-18)");
    assert_eq!(shown(&own()), "S-1-5-21-1001");
}
