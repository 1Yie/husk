"""Bound disk fault injection to an explicitly supplied, tiny scratch mount."""
import errno
import os
import tempfile
from contextlib import contextmanager
from pathlib import Path


def _checked_mount(path):
    mount = Path(path).resolve(strict=True)
    stat = os.statvfs(mount)
    if not mount.is_mount() or not 0 < stat.f_blocks * stat.f_frsize <= 64 * 1024**2:
        raise ValueError("ENOSPC test requires a disposable mount of at most 64 MiB")
    return mount


def disposable_mount(path):
    # Check before creating the temporary home, including hidden entries.
    mount = _checked_mount(path)
    if next(mount.iterdir(), None) is not None:
        raise ValueError("ENOSPC test requires an empty disposable mount")
    return mount


@contextmanager
def full_disk(mount):
    # Our temporary home is present now. Recheck the mount and capacity,
    # and bound total bytes even if the filesystem defers allocation.
    with tempfile.TemporaryFile(dir=_checked_mount(mount), buffering=0) as file:
        for size in (65536, 4096):
            try:
                for _ in range(64 * 1024**2 // size + 1):
                    file.write(os.urandom(size))
                raise AssertionError("mount did not fill")
            except OSError as error:
                if error.errno != errno.ENOSPC:
                    raise
        yield
