#!/usr/bin/env python3
"""Stage the fixed arm64 APK payload from verified build inputs; no installation."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tarfile
import tempfile

HERE = Path(__file__).resolve().parent
ROOTFS = Path(os.environ.get('PREFIX', '/data/data/com.termux/files/usr')) / 'var/lib/proot-distro/containers/ubuntu/rootfs'
PINS = json.loads((HERE / 'pins.json').read_text())


def verified(data, expected, name):
    if hashlib.sha256(data).hexdigest() != expected:
        raise ValueError(f'{name}: unexpected SHA-256; refusing to stage')
    return data


def glibc_pair(archive):
    pin = PINS['glibc_deb']
    prefix = 'data/data/com.termux/files/usr/glibc/lib/'
    images = {}
    # Read only the two named regular members, not package scripts or links.
    # Check and decompress the very same open file.
    with archive.open('rb') as deb:
        if hashlib.file_digest(deb, 'sha256').hexdigest() != pin['sha256']:
            raise ValueError('unexpected glibc .deb SHA-256')
        deb.seek(0)
        with subprocess.Popen(['dpkg-deb', '--fsys-tarfile', '-'], stdin=deb,
                              stdout=subprocess.PIPE) as unpack:
            with tarfile.open(fileobj=unpack.stdout, mode='r|') as tar:
                for entry in tar:
                    path = entry.name.removeprefix('./')
                    name = path.removeprefix(prefix)
                    if path != prefix + name or name not in pin['members']:
                        continue
                    if not entry.isfile() or name in images:
                        raise ValueError(f'unexpected archive member {path}')
                    data = tar.extractfile(entry).read()
                    images[name] = verified(data, pin['members'][name], name)
            unpack.stdout.read()  # consume trailing tar padding before waiting
            if unpack.wait():
                raise ValueError('dpkg-deb failed')
    if images.keys() != pin['members'].keys():
        raise ValueError('missing loader or libc in archive')
    return images


def no_permission_retry(image, at, before, after):
    # In the exact pinned Termux mprotect.c build, replace b.ne <return -1>
    # with b <return -1>. Keep the kernel syscall, errno store, and epilogue.
    # Thus even EACCES cannot reach the package's anonymous RWX mapping retry.
    # This creates APK input bytes on the build host; no mapping is modified.
    if int.from_bytes(image[at:at+4], 'little') != before:
        raise ValueError('unexpected mprotect implementation; review glibc pin')
    return image[:at] + after.to_bytes(4, 'little') + image[at+4:]


def publish(path, mode, write):
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as f:
        tmp = Path(f.name)
    try:
        write(tmp)
        tmp.chmod(mode)
        tmp.replace(path)
    finally:
        tmp.unlink(missing_ok=True)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('glibc_deb', type=Path)
    p.add_argument('--rootfs', type=Path, default=ROOTFS)
    p.add_argument('--worker', type=Path, help='glibc-linked workspace worker')
    p.add_argument('--output', type=Path, default=HERE.parents[1] / 'target/android-glibc')
    opt = p.parse_args()
    # ubuntu-run names the Cargo target directory after the checkout.
    worker = opt.worker or (opt.rootfs / 'root/cargo-target' / HERE.parents[1].name
                            / 'aarch64-unknown-linux-gnu/debug/vst-audio-worker')
    if not worker.is_file():
        p.error(f'build the glibc worker first: {worker}')
    pair = glibc_pair(opt.glibc_deb)
    gcc = PINS['libgcc_s']
    unwind = verified((opt.rootfs / gcc['member']).read_bytes(), gcc['member_sha256'], gcc['member'])
    out = opt.output.resolve()
    rtld = out / 'native/libvst_rtld.so'
    lib = out / 'files/lib'
    exe = out / 'files/worker'
    # Both branches target the existing, non-retrying errno return path.
    loader = no_permission_retry(pair['ld-linux-aarch64.so.1'], 0x1f498, 0x540009e1, 0x1400004f)
    libc = no_permission_retry(pair['libc.so.6'], 0xf1240, 0x54000ac1, 0x14000056)
    for path, mode, data in ((rtld, 0o500, loader), (lib / 'libc.so.6', 0o400, libc),
                             (lib / 'libgcc_s.so.1', 0o400, unwind)):
        publish(path, mode, lambda tmp: tmp.write_bytes(data))
    publish(exe, 0o400, lambda tmp: subprocess.run(['llvm-strip', '-s', '-o', tmp, worker], check=True))
    print(json.dumps([str(rtld), '--inhibit-cache', '--library-path', str(lib), str(exe)]))


if __name__ == '__main__':
    main()
