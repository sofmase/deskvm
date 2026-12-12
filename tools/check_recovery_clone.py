"""macOS APFS recovery crash test, only for the disposable DeskVM fixture."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack, closing
import ctypes
import fcntl
import os
from pathlib import Path
import select
import signal
import sqlite3
import statistics
import time


def _mark(path, count):
    # Widen the syscall's duration with harmless extended attributes on the
    # retired test image. None are written inside the guest file system.
    libc = ctypes.CDLL(None, use_errno=True)
    set_attr = libc.setxattr
    set_attr.argtypes = [ctypes.c_char_p, ctypes.c_char_p, ctypes.c_char_p,
                         ctypes.c_size_t, ctypes.c_uint32, ctypes.c_int]
    get_names = libc.listxattr
    get_names.argtypes = [ctypes.c_char_p, ctypes.c_char_p, ctypes.c_size_t, ctypes.c_int]
    get_names.restype = ctypes.c_ssize_t
    prefix = b"test.deskvm.recovery."
    encoded = os.fsencode(path)
    for index in range(count):
        name = prefix + str(index).encode()
        # XATTR_CREATE and XATTR_NOFOLLOW. Never replace any pre-existing data.
        if set_attr(encoded, name, b'x' * 1024, 1024, 0, 0x02 | 0x01):
            raise OSError(ctypes.get_errno(), os.strerror(ctypes.get_errno()))

    def count_marks(candidate):
        filename = os.fsencode(candidate)
        size = get_names(filename, None, 0, 1)
        assert 0 < size < 2 << 20
        names = ctypes.create_string_buffer(size)
        assert get_names(filename, names, size, 1) == size
        return sum(n.startswith(prefix) for n in names.raw.split(b'\0'))

    assert count_marks(path) == count
    return count_marks


def _watch(stack, queue, path):
    fd = os.open(path, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    stack.callback(os.close, fd)
    event = select.kevent(fd, filter=select.KQ_FILTER_VNODE, fflags=select.KQ_NOTE_WRITE,
                          flags=select.KQ_EV_ADD | select.KQ_EV_CLEAR)
    queue.control([event], 0, 0)
    return fd


def _notice(queue, fd):
    events = queue.control([], 2, 4)
    assert len(events) == 1 and events[0].ident == fd and events[0].fflags & select.KQ_NOTE_WRITE, events
    return time.time_ns()


def _sync(path):
    # Match the two directory syncs in lifecycle::private_dir.
    fd = os.open(path, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        try:
            fcntl.fcntl(fd, fcntl.F_FULLFSYNC)
        except OSError:
            os.fsync(fd)
    finally:
        os.close(fd)


def _calibrate(root, disk, count_marks, count):
    # Same APFS volume and source as the actual attempt. Control clones must
    # stamp the output during the call and notify the parent directory on write.
    clone = ctypes.CDLL(None, use_errno=True).clonefile
    clone.argtypes = [ctypes.c_char_p, ctypes.c_char_p, ctypes.c_uint32]
    clone.restype = ctypes.c_int
    samples = []
    for index in range(3):
        folder = root / f"control-{index}"
        created = time.time_ns()
        folder.mkdir(mode=0o700)
        target = folder / "source-disk"
        with ExitStack() as stack:
            queue = stack.enter_context(closing(select.kqueue()))
            fd = _watch(stack, queue, folder)
            _sync(folder)
            _sync(root)
            begin = time.time_ns()
            if clone(os.fsencode(disk), os.fsencode(target), 1):
                raise OSError(ctypes.get_errno(), os.strerror(ctypes.get_errno()))
            end = time.time_ns()
            _notice(queue, fd)
            stamp = target.stat().st_ctime_ns
            assert begin < stamp < end and count_marks(target) == count
            samples.append(dict(sync_us=(begin - created) // 1000,
                                stamp_us=(stamp - begin) // 1000,
                                call_us=(end - begin) // 1000))
        target.unlink()
        folder.rmdir()
    return samples


def interrupt(lib, state, disk, before, sha, retired, until):
    """Send SIGKILL to the fixture's broker between clone metadata and publication."""
    if not __debug__:
        raise RuntimeError("Enable assertions for this test")
    root = lib.root
    assert root.name.startswith("dvm-recover-") and root.parent.resolve() == Path("/tmp").resolve()
    session = state["session"]
    assert state["phase"] == "lost" and state["active"] is None
    assert disk == root / ".workspaces" / session / "disk" and disk.is_file()
    assert disk.resolve().is_relative_to(root.resolve()) and not disk.is_symlink()
    assert lib.env["DESKVM_ROOT"] == str(root) and retired(lib, session)
    process = lib.process
    assert process and process.poll() is None and process.args == [lib.binary, "gui"]
    folder = root / ".workspaces/runtime" / session / "file-recovery"
    folder.mkdir(parents=True, mode=0o700, exist_ok=True)
    assert folder.resolve().is_relative_to(root.resolve()) and not list(folder.iterdir())
    count = 16500
    marks = _mark(disk, count)
    control = _calibrate(root, disk, marks, count)
    print("Control clones", control, flush=True)
    # Timing selects a window to attempt. Acceptance uses observed events only.
    stamps = statistics.median(c["stamp_us"] for c in control)
    durations = statistics.median(c["call_us"] for c in control)
    syncs = statistics.median(c["sync_us"] for c in control)
    delay = (syncs + stamps + (durations - stamps) * .42) / 1_000_000
    assert .001 < delay < 1
    with ThreadPoolExecutor(max_workers=1) as pool, ExitStack() as stack:
        q = stack.enter_context(closing(select.kqueue()))
        parent = _watch(stack, q, folder)
        pending = pool.submit(lib.cli, "workspace", "owner", data={
            "action": "recover_review", "session": session, "version": state["version"]})
        begin = _notice(q, parent)
        mono_begin = time.monotonic_ns()
        attempt, = folder.iterdir()
        assert len(attempt.name) == 32 and all(c in "0123456789abcdef" for c in attempt.name)
        child = _watch(stack, q, attempt)
        target = attempt / "source-disk"
        remaining = delay - (time.monotonic_ns() - mono_begin) / 1e9
        assert remaining > 0, "The fixture missed the start of the clone."
        time.sleep(remaining)
        assert not q.control([], 2, 0), "The clone was already visible. This trial is inconclusive."
        assert not pending.done() and lib.process is process and process.poll() is None
        about_to_signal = time.time_ns()
        process.kill()
        sent = time.time_ns()
        # Require an empty kernel event queue even after a further millisecond.
        # A timer alone, a surviving copy or a late reader are insufficient.
        assert not q.control([], 2, 0), "Publication overlapped the signal. Inconclusive."
        time.sleep(.001)
        assert not q.control([], 2, 0), "No clear margin after the signal. Inconclusive."
        after_poll = time.time_ns()
        try:
            published = _notice(q, child)
        except AssertionError:
            raise AssertionError("No clone publication was observed after the signal. Inconclusive.") from None
        elapsed = time.monotonic_ns() - mono_begin
        assert process.wait(timeout=10) == -signal.SIGKILL
        assert pending.result(timeout=10).returncode != 0
    assert list(attempt.iterdir()) == [target]
    stamp = target.stat().st_ctime_ns
    delta = dict(stamp_us=(stamp - begin) // 1000, signal_start_us=(about_to_signal - begin) // 1000,
                 signal_sent_us=(sent - begin) // 1000, no_publication_us=(after_poll - begin) // 1000,
                 publication_observed_us=(published - begin) // 1000, elapsed_us=elapsed // 1000)
    print("Observed recovery attempt", delta, flush=True)
    assert abs((published - begin) - elapsed) < 250_000, "Clock moved during the sample."
    assert begin < stamp and stamp + 1_000_000 < about_to_signal, "No evidence of work before the signal."
    assert after_poll - sent >= 1_000_000 and published > after_poll, "No clear publication margin."
    assert target.stat().st_ino != disk.stat().st_ino and marks(target) == count
    assert sha(target) == before == sha(disk)
    assert retired(lib, session)

    def charges():
        with sqlite3.connect(root / ".workspaces/workspaces.sqlite") as db:
            assert not db.execute("SELECT 1 FROM captured_reviews WHERE session=?", (session,)).fetchall()
            return db.execute("SELECT key FROM workspace_storage WHERE session=? AND kind='file_recovery'",
                              (session,)).fetchall()
    assert charges() == [(attempt.name,)]

    lib.start()
    until(charges, lambda rows: not rows)
    until(lambda: list(folder.glob("*")), lambda paths: not paths)
    until(lambda: lib.rpc(None, "capacity"), lambda s: s["used_vms"] == 0)
    assert sha(disk) == before and marks(disk) == count
    print("PASS: SIGKILL between APFS metadata and publication, real reservation cleared on restart", flush=True)
    return dict(attributes=count, control=control, timeline=delta, broker_status=process.returncode,
                copy_complete=True, source_sha256=before, only_clone_before_restart=True,
                original_unchanged=True, reservation_reconciled=True, no_review_before_retry=True)
