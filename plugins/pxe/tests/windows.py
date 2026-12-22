#!/usr/bin/env python3
"""Isolated integration tests with genisoimage, smbprotocol and a packaged plugin.

Uses synthetic optical media by default. Pass --iso to compare a real
installation source over SMB against 7-Zip. Use vm.py for Windows Setup.
"""

import argparse
import hashlib
import os
import re
import shutil
import socket
import struct
import subprocess
import tempfile
import urllib.error
import uuid
from pathlib import Path

import lifecycle
import smbclient
import vm
from smbprotocol.exceptions import SMBOSError
from smbprotocol.header import NtStatus


def wim(arch=9, part=1, parts=1):
    header = bytearray(208)
    header[:8] = b"MSWIM\0\0\0"
    struct.pack_into("<I", header, 8, len(header))
    struct.pack_into("<HHI", header, 40, part, parts, 1)
    xml = (
        f'<WIM><IMAGE INDEX="1"><WINDOWS><ARCH>{arch}</ARCH>'
        "<VERSION><BUILD>20348</BUILD></VERSION></WINDOWS></IMAGE></WIM>"
    ).encode("utf-16")
    struct.pack_into("<QQQ", header, 72, len(xml), len(header), len(xml))
    struct.pack_into("<I", header, 120, 1)
    return bytes(header) + xml


def bcd(wim_path, sdi_path, default=True):
    """Small synthetic hive with real key/value offsets, including an unused WIM path."""
    loader = "{12345678-1111-2222-3333-123456789abc}"
    options = "{7619dcc8-fafe-11d9-b411-000476eba25f}"
    device = bytearray(140)
    device[:16] = uuid.UUID(options).bytes_le
    device[32] = 3
    device[68] = 5
    device.extend((wim_path + "\0").encode("utf-16le"))
    cells = bytearray(32)
    struct.pack_into("<4sII", cells, 0, b"hbin", 0, 4096)

    def cell(data):
        offset = len(cells)
        size = (len(data) + 11) & ~7
        cells.extend(struct.pack("<i", -size) + data + bytes(size - 4 - len(data)))
        return offset

    def key(name, children):
        node = bytearray(76)
        struct.pack_into("<2sH", node, 0, b"nk", 0x20)
        struct.pack_into("<H", node, 72, len(name))
        if isinstance(children, dict):
            ids = [key(k, v) for k, v in sorted(children.items())]
            index = cell(struct.pack(f"<2sH{len(ids)}I", b"li", len(ids), *ids))
            struct.pack_into("<III", node, 20, len(ids), 0, index)
        else:
            kind, data = children
            vk = cell(struct.pack("<2sHIIIHH", b"vk", 7, len(data), cell(data), kind, 1, 0) + b"Element")
            struct.pack_into("<II", node, 36, 1, cell(struct.pack("<I", vk)))
        return cell(node + name.encode("ascii"))

    cell("\\Unrelated\\Backup.WIM\0".encode("utf-16le"))
    objects = {
        loader: {"Elements": {"11000001": (3, device), "21000001": (3, device)}},
        options: {"Elements": {"32000004": (1, (sdi_path + "\0").encode("utf-16le"))}},
        "{9dea862c-5cdd-4e70-acc1-f32b344d4795}": {
            "Elements": {"23000003": (1, (loader + "\0").encode("utf-16le"))}
            if default else {"24000001": (7, (loader + "\0\0").encode("utf-16le"))}
        },
    }
    root = key("System", {"Objects": objects})
    header = bytearray(4096)
    header[:4] = b"regf"
    struct.pack_into("<7I", header, 20, 1, 3, 0, 1, root, 4096, 1)
    checksum = 0
    for word in struct.unpack_from("<127I", header):
        checksum ^= word
    struct.pack_into("<I", header, 508, checksum)
    return header + cells.ljust(4096, b"\0")


def fixture(root, edition):
    tree = root / edition
    src = tree / "sources"
    src.mkdir(parents=True)
    (tree / "boot").mkdir()
    (tree / "boot/BCD").write_bytes(b"regf test")
    (tree / "boot/boot.sdi").write_bytes(b"$SDI test")
    (src / "boot.wim").write_bytes(wim(12 if edition == "arm64" else 9))
    if edition in ("pe", "arm64"):
        (tree / "boot/BCD").write_bytes(bcd(r"\Sources\Boot.wim", r"\Boot\Boot.sdi"))
    elif edition in ("custom", "mismatch", "unsafe", "corrupt", "no_sdi", "no_x64", "bad_target"):
        pe = tree / "Custom-PE"
        pe.mkdir()
        (src / "boot.wim").rename(pe / "Main64.WIM")
        (src / "boot.wim").write_bytes(wim(0))
        if edition == "no_x64":
            (pe / "Main64.WIM").write_bytes(wim(0))
        if edition == "no_sdi":
            (tree / "boot/boot.sdi").unlink()
        if edition == "bad_target":
            (pe / "Main64.WIM").rename(pe / "Different.wim")
        (pe / "Drivers.wim").write_bytes(wim())
        (pe / "Backup.wim").write_bytes(wim())
        path = r"\Custom-PE\Main64.WIM" if edition != "unsafe" else r"\Custom-PE\bad && reboot.wim"
        hive = bcd(path, r"\Boot\Boot.sdi")
        if edition == "corrupt":
            struct.pack_into("<I", hive, 36, 0xFFFFFFFF)
        (tree / "boot/BCD").write_bytes(hive)
        if edition == "mismatch":
            (tree / "efi/microsoft/boot").mkdir(parents=True)
            (tree / "efi/microsoft/boot/bcd").write_bytes(bcd(r"\Custom-PE\Backup.wim", r"\Boot\Boot.sdi"))
    elif edition in ("wepe", "no_manager", "ambiguous_bios"):
        pe = tree / "WEPE"
        pe.mkdir()
        (src / "boot.wim").rename(pe / "WEPE64.WIM")
        (tree / "boot/boot.sdi").rename(pe / "WEPE.SDI")
        (pe / "WEPE64").write_bytes(b"\xe9\xd5\x01\xeb\x04\x90".ljust(8192, b"\0"))
        (pe / "B64").write_bytes(bcd(r"\WEPE\WEPE64.WIM", r"\WEPE\WEPE.SDI", False))
        (tree / "boot/BCD").write_bytes(bcd(r"\WEPE\WEPE64.WIM", r"\WEPE\WEPE.SDI"))
        if edition == "ambiguous_bios":
            shutil.copyfile(pe / "B64", pe / "B1")
        if edition == "no_manager":
            (pe / "WEPE64").unlink()
        (tree / "EFI/BOOT").mkdir(parents=True)
        (tree / "EFI/Microsoft/Boot").mkdir(parents=True)
        (tree / "EFI/BOOT/BOOTX64.EFI").write_bytes(b"MZ UEFI loader")
        (tree / "boot/BCD").rename(tree / "EFI/Microsoft/Boot/BCD")
    else:
        (tree / "setup.exe").write_bytes(b"MZ test setup")
        (src / "setup.exe").write_bytes(b"corrupt" if edition == "badsetup" else b"MZ test setup")
        if edition in ("split", "incomplete", "wrongpart"):
            (src / "install.swm").write_bytes(wim(part=2 if edition == "wrongpart" else 1, parts=2))
            if edition in ("split", "wrongpart"):
                (src / "install2.swm").write_bytes(wim(part=2, parts=2))
        elif edition != "missing":
            ext = "esd" if edition == "esd" else "wim"
            (src / f"install.{ext}").write_bytes(wim() + b"12345678" * 120000)
    target = root / (edition + ".iso")
    args = [] if edition in ("esd", "wepe") else ["-udf"]
    vm.run("genisoimage", "-quiet", "-R", "-J", *args, "-o", target, tree)
    return target


def fetch(path):
    with vm.http_client.open("http://192.168.50.1:8090" + path, timeout=4) as response:
        return response.read()


def check_source(root, iso):
    # Compare complete streams, including WIM files that span multiple UDF extents.
    sources = smbclient.listdir(root + r"\sources")
    paths = ["setup.exe", "sources/setup.exe", "sources/autorun.dll"]
    paths += [
        f"sources/{n}"
        for n in sources
        if re.fullmatch(r"install(\d*\.swm|\.wim|\.esd)", n, re.IGNORECASE)
    ]
    assert len(paths) > 3
    for path in paths:
        with subprocess.Popen(["7z", "x", "-so", iso, path], stdout=subprocess.PIPE) as proc:
            expected = hashlib.file_digest(proc.stdout, "sha256").digest()
            assert proc.wait() == 0
        with smbclient.open_file(root + "\\" + path.replace("/", "\\"), "rb") as handle:
            digest = hashlib.sha256()
            while block := handle.read(1 << 20):
                digest.update(block)
            assert handle.tell() > 0 and digest.digest() == expected, path
            print(path, handle.tell(), digest.hexdigest(), flush=True)


def check_client(action, media, iso=None):
    assert not os.path.samefile("/proc/self/ns/net", "/proc/1/ns/net")
    assert {n for _, n in socket.if_nameindex()} == {"lan50", "lan60", "lo"}
    with socket.socket() as sock:
        sock.settimeout(1)
        assert sock.connect_ex(("192.168.60.1", 445)) != 0
    prefix = f"/boot/{media}/"
    if action == "hidden":
        assert media.encode() not in fetch("/menu.ipxe")
        for path in ("boot.wim", "bios.bcd", "bootmgr", "bootx64.efi", "onekvm.cmd", "wimboot"):
            try:
                fetch(prefix + path)
                raise AssertionError("Revoked boot file still accessible")
            except urllib.error.HTTPError as error:
                assert error.code in (404, 410, 503)
        return

    script = fetch(prefix + "boot.ipxe")
    if action in ("wepe", "custom"):
        assert b"onekvm.cmd" not in script and b"winpeshl.ini" not in script
        assert b"backup" not in script.lower() and b"drivers" not in script.lower()
        if action == "custom":
            assert b"alias=custom-pe\n" in script and b"/boot.wim main64.wim\n" in script
            assert fetch(prefix + "boot.wim") == wim()
            for path in ("drivers.wim", "custom-pe/main64.wim", "backup.wim", "onekvm.cmd"):
                try:
                    fetch(prefix + path)
                    raise AssertionError("Unexpected PE resource exposed")
                except urllib.error.HTTPError as error:
                    assert error.code == 404
            return
        assert b"alias=wepe\n" in script and b"/boot.wim wepe64.wim\n" in script
        assert b"/bios.bcd b64\n" in script
        assert fetch(prefix + "wimboot").startswith(b"MZ")
        assert fetch(prefix + "boot.wim") == wim()
        assert fetch(prefix + "boot.sdi") == b"$SDI test"
        assert fetch(prefix + "bootmgr") == b"\xe9\xd5\x01\xeb\x04\x90".ljust(8192, b"\0")
        assert fetch(prefix + "bios.bcd") == bcd(r"\WEPE\WEPE64.WIM", r"\WEPE\WEPE.SDI", False)
        assert fetch(prefix + "bootx64.efi") == b"MZ UEFI loader"
        assert fetch(prefix + "BCD") == bcd(r"\WEPE\WEPE64.WIM", r"\WEPE\WEPE.SDI")
        return
    assert b"/wimboot" in script and b"/boot.wim" in script
    assert b"untrusted" not in script
    assert fetch(prefix + "wimboot").startswith(b"MZ")
    if iso is None:
        assert fetch(prefix + "boot.wim") == wim()
        assert script.index(b"/BCD") < script.index(b"/boot.sdi") < script.index(b"/boot.wim")
        expected = bcd(r"\Sources\Boot.wim", r"\Boot\Boot.sdi") if action == "pe" else b"regf test"
        assert fetch(prefix + "BCD") == expected
        assert fetch(prefix + "boot.sdi") == b"$SDI test"
    if action == "pe":
        assert b"onekvm.cmd" not in script
        return
    assert b"onekvm.cmd" in fetch(prefix + "winpeshl.ini")
    mount = fetch(prefix + "onekvm.cmd").decode("ascii")
    assert "untrusted" not in mount and "setup.exe" in mount
    match = re.search(r"\\([0-9a-f]{32}) ([0-9a-f]{32}) /user:(\w+)", mount)
    assert match and match[1] == media
    host = "192.168.50.1"
    root = rf"\\{host}\{media}"
    session = smbclient.register_session(
        host, username=match[3], password=match[2], connection_timeout=5, require_signing=True
    )
    try:
        assert session.signing_required
        if iso:
            check_source(root, iso)
            return
        assert "sources" in smbclient.listdir(root)
        assert "install.wim" in smbclient.listdir(root + r"\sources", search_pattern="*.wim")
        with smbclient.open_file(root + r"\SOURCES\Install.wim", mode="rb") as handle:
            assert handle.read(len(wim())) == wim()
            handle.seek(len(wim()) + 65535)
            assert handle.read(131072) == b"81234567" * 16384
            handle.seek(-8, 2)
            assert handle.read() == b"12345678"
        for path in (r"\setup.exe", r"\created.txt"):
            try:
                with smbclient.open_file(root + path, mode="wb"):
                    raise AssertionError("Read-only share accepted a write")
            except SMBOSError as error:
                assert error.ntstatus == NtStatus.STATUS_ACCESS_DENIED
        print("Signed SMB access and read-only media confirmed", flush=True)
    finally:
        smbclient.reset_connection_cache()


def test(binary, host, data, check):
    config = vm.default_config()
    name = "Windows 中文 $untrusted.ISO"
    source = fixture(data, "wim")
    iso = host.images / name
    shutil.copyfile(source, iso)
    invalid = (
        "arm64", "missing", "incomplete", "wrongpart", "badsetup", "mismatch", "unsafe",
        "corrupt", "no_sdi", "no_x64", "bad_target", "no_manager", "ambiguous_bios",
    )
    for kind in (*invalid, "split", "esd", "pe", "wepe", "custom"):
        shutil.copyfile(fixture(data, kind), host.images / (kind + ".iso"))
    with vm.plugin(host, binary, data, config):
        fields = vm.control(host)["fields"]
        by_name = {i["name"]: i for i in fields["images"]}
        assert by_name[name].get("kind") == "windows", by_name
        assert by_name["pe.iso"]["kind"] == "winpe"
        assert by_name["split.iso"]["kind"] == by_name["esd.iso"]["kind"] == "windows"
        for kind in invalid:
            assert by_name[kind + ".iso"]["reason"]
        config.update(library=fields["library"]["id"], mode="proxy")
        first = by_name[name]["id"]
        pe = by_name["pe.iso"]["id"]
        wepe = by_name["wepe.iso"]["id"]
        assert by_name["wepe.iso"]["kind"] == "winpe"

        custom = by_name["custom.iso"]["id"]
        assert by_name["custom.iso"].get("kind") == "winpe", by_name["custom.iso"]
    config["selected"] = [pe, wepe, custom]
    with vm.plugin(host, binary, data, config):
        vm.start_service(host)
        check("pe", pe)
        check("wepe", wepe)
        check("custom", custom)
        check("hidden", first)
        assert not vm.control(host)["fields"]["smb"]
        with socket.socket() as free:
            free.bind(("", 445))

    config["selected"] = [first]
    log = data / "plugin.log"
    with log.open("w") as writer, vm.plugin(host, binary, data, config, stderr=writer):
        with socket.socket() as busy:
            busy.bind(("", 445))
            busy.listen()
            vm.control(host, "start_serving")
            lifecycle.wait_for(host, lambda s: "TCP port 445" in (s["problem"] or ""))
        vm.assert_ports_released()
        vm.start_service(host)
        lifecycle.wait_for(host, lambda s: s["smb"])
        check("visible", first)
        check("hidden", wepe)
        fields = vm.control(host)["fields"]
        assert fields["smb_bytes"] >= 131072
        assert "last" not in fields
        assert f"HTTP 192.168.50.2 boot.wim {by_name[name]['title']}" in log.read_text()
        pending = iso.with_suffix(".part")
        shutil.copyfile(source, pending)
        pending.replace(iso)
        lifecycle.wait_for(host, lambda s: not s["smb"])
        assert vm.control(host)["fields"]["smb_bytes"] == 0
        check("hidden", first)
        with socket.socket() as free:
            free.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            free.bind(("", 445))

    config["selected"] = [pe]
    for path in host.images.iterdir():
        if path.name != "pe.iso":
            path.unlink()
    with vm.plugin(host, binary, data, config):
        vm.start_service(host)
        shutil.copyfile(source, iso)
        fields = lifecycle.wait_for(host, lambda s: any(i["name"] == name for i in s["images"]))
        uploaded = next(i for i in fields["images"] if i["name"] == name)
        assert not uploaded["published"] and not fields["smb"] and not fields["problem"]
        current = uploaded["id"]
        check("hidden", current)
        check("pe", pe)

    config["selected"] = [current]
    with vm.plugin(host, binary, data, config):
        vm.start_service(host)
        lifecycle.wait_for(host, lambda s: s["smb"])
        check("visible", current)
        iso.unlink()
        lifecycle.wait_for(host, lambda s: not s["smb"])
        check("hidden", current)
        vm.control(host, "stop_serving")
        vm.assert_ports_released()
    print("Windows, WinPE, WIM/ESD/SWM validation, SMB isolation and hot updates passed")


def compare(binary, iso):
    iso = iso.resolve(strict=True)
    vm.prepare_network()
    config = vm.default_config()
    with (
        vm.test_host(iso.parent) as (host, data),
        lifecycle.client_networks("windows") as check,
    ):
        with vm.plugin(host, binary, data, config):
            fields = vm.control(host)["fields"]
            image = next(i for i in fields["images"] if i["name"] == iso.name)
            assert image.get("kind") == "windows", image
        media = image["id"]
        config.update(library=fields["library"]["id"], selected=[media], mode="proxy")
        with vm.plugin(host, binary, data, config):
            vm.start_service(host)
            lifecycle.wait_for(host, lambda s: s["smb"])
            check("compare", media, str(iso), timeout=1800)
            vm.control(host, "stop_serving")
            vm.assert_ports_released()
    print("Complete Windows installation source verified against 7-Zip")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--binary", type=Path, default=Path("target/plugin-fast/release/one-kvm-plugin-pxe")
    )
    parser.add_argument(
        "--iso", type=Path, help="Verify a real Windows ISO instead of synthetic tests"
    )
    args = parser.parse_args()
    if args.iso:
        compare(args.binary, args.iso)
        return
    vm.prepare_network()
    with (
        tempfile.TemporaryDirectory() as temp,
        vm.test_host(Path(temp)) as (host, data),
        lifecycle.client_networks("windows") as check,
    ):
        test(args.binary, host, data, check)


if __name__ == "__main__":
    main()
