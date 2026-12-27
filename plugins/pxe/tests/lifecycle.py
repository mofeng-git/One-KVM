#!/usr/bin/env python3
"""Isolated Linux integration tests. Run with unshare --net and a packaged PXE binary."""

import argparse
import contextlib
import os
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time
import urllib.error
from pathlib import Path

import vm


def fixture(root):
    """Just enough optical metadata to exercise the real parser, never boot this image."""
    tree = root / "disc"
    live = tree / "live"
    live.mkdir(parents=True)
    (tree / ".disk").mkdir()
    (tree / ".disk/info").write_text("Debian GNU/Linux Live 13.8.0 amd64")
    kernel = bytearray(4096)
    kernel[0x202:0x206] = b"HdrS"
    kernel[0x236] = 1
    (live / "vmlinuz").write_bytes(kernel)
    (live / "initrd.img").write_bytes(b"initrd")
    (live / "filesystem.squashfs").write_bytes(b"local payload")
    image = root / "test.iso"
    vm.run("genisoimage", "-quiet", "-R", "-V", "d-live 13.8.0 amd64", "-o", image, tree)
    return image


@contextlib.contextmanager
def client_networks(module="lifecycle"):
    # The client has one NIC on the selected bridge, and one on an unrelated LAN.
    with subprocess.Popen(["unshare", "--net", "sleep", "infinity"]) as namespace:
        try:
            ns = ["nsenter", "-t", str(namespace.pid), "-n"]
            for _ in range(50):
                if not os.path.samefile(f"/proc/{namespace.pid}/ns/net", "/proc/self/ns/net"):
                    break
                time.sleep(0.02)
            else:
                raise RuntimeError("Failed to create the client network namespace")
            for i in (50, 60):
                vm.run(
                    "ip",
                    "link",
                    "add",
                    f"peer{i}",
                    "type",
                    "veth",
                    "peer",
                    "name",
                    f"lan{i}",
                    "netns",
                    str(namespace.pid),
                )
                if i == 50:
                    vm.run("ip", "link", "set", "peer50", "master", "pxe0")
                else:
                    vm.run("ip", "addr", "add", "192.168.60.1/24", "dev", "peer60")
                vm.run("ip", "link", "set", f"peer{i}", "up")
                vm.run(*ns, "ip", "addr", "add", f"192.168.{i}.2/24", "dev", f"lan{i}")
                vm.run(*ns, "ip", "link", "set", f"lan{i}", "up")

            def check(*args, timeout=25):
                subprocess.run(
                    [
                        *ns,
                        sys.executable,
                        "-B",
                        "-c",
                        "import importlib,sys; importlib.import_module(sys.argv[1]).check_client(*sys.argv[2:])",
                        module,
                        *args,
                    ],
                    cwd=Path(__file__).parent,
                    check=True,
                    timeout=timeout,
                )

            yield check
        finally:
            namespace.terminate()


def discover(nic, wait, *, arm64=False):
    packet = bytearray(300)
    packet[:4] = bytes([1, 1, 6, 0])
    packet[4:8] = os.urandom(4)
    packet[10] = 0x80
    packet[28:34] = bytes([2]) + os.urandom(5)
    options = bytes([99, 130, 83, 99, 53, 1, 1])
    if arm64:
        vendor = b"PXEClient:Arch:00011:UNDI:003000"
        options += bytes([60, len(vendor)]) + vendor + bytes([93, 2, 0, 11])
    options += bytes([255])
    packet[236 : 236 + len(options)] = options
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
        sock.setsockopt(socket.SOL_SOCKET, socket.SO_BINDTODEVICE, nic.encode())
        sock.setsockopt(socket.SOL_SOCKET, socket.SO_BROADCAST, 1)
        sock.settimeout(wait)
        sock.bind(("", 68))
        sock.sendto(packet, ("255.255.255.255", 67))
        try:
            reply = sock.recv(1500)
        except TimeoutError:
            return None
        assert reply[4:8] == packet[4:8]
        # Neither an ordinary DHCP client nor ARM64 firmware should be sent
        # an x86 bootstrap in the BOOTP file field or DHCP options.
        assert not any(s in reply for s in (b".kpxe", b".efi", b"boot.ipxe"))
        return socket.inet_ntoa(reply[16:20])


def tftp(address):
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
        sock.settimeout(0.8)
        sock.sendto(b"\0\1boot.ipxe\0octet\0", (address, 69))
        try:
            reply, source = sock.recvfrom(1024)
        except TimeoutError:
            return None
        assert reply[:4] == b"\0\3\0\1", reply
        sock.sendto(b"\0\4\0\1", source)
        return reply[4:]


def check_client(mode, image_id):
    assert not os.path.samefile("/proc/self/ns/net", "/proc/1/ns/net")
    assert {name for _, name in socket.if_nameindex()} == {"lan50", "lan60", "lo"}
    url = "http://192.168.50.1:8090"
    assert b"http://192.168.50.1:8090/menu.ipxe" in tftp("192.168.50.1")
    assert tftp("192.168.60.1") is None
    with socket.socket() as sock:
        sock.settimeout(1)
        assert sock.connect_ex(("192.168.60.1", 8090)) != 0
    with vm.http_client.open(url + "/menu.ipxe", timeout=2) as response:
        menu = response.read().decode("ascii")
    assert "untrusted" not in menu and (image_id in menu) == (mode != "hidden")
    try:
        with vm.http_client.open(
            f"{url}/boot/{image_id}/filesystem.squashfs", timeout=2
        ) as response:
            assert mode != "hidden" and response.read() == b"local payload"
    except urllib.error.HTTPError as error:
        assert mode == "hidden" and error.code in (404, 410)
    if mode != "hidden":
        assert discover("lan60", 1) is None
        offer = discover("lan50", 5 if mode == "server" else 1)
        unsupported = discover("lan50", 5 if mode == "server" else 1, arm64=True)
        if mode == "server":
            assert offer and offer.startswith("192.168.50.")
            assert unsupported and unsupported.startswith("192.168.50.")
        else:
            assert offer is None
            assert unsupported in (None, "0.0.0.0")


def wait_for(host, predicate):
    for _ in range(120):
        state = vm.control(host)["fields"]
        if predicate(state):
            return state
        time.sleep(0.1)
    raise AssertionError(state)


def dnsmasq_child(adapter):
    tasks = Path(f"/proc/{adapter.pid}/task")
    children = [pid for path in tasks.glob("*/children") for pid in path.read_text().split()]
    assert len(children) == 1, children
    child = Path("/proc") / children[0]
    argv = (child / "cmdline").read_bytes().decode().split("\0")
    root = Path(next(a.split("=", 1)[1] for a in argv if a.startswith("--tftp-root=")))
    assert root.parent == Path("/tmp") and root.name.startswith("one-kvm-pxe-")
    assert {p.name for p in root.iterdir()} == {
        "boot.ipxe",
        "undionly.kpxe",
        "ipxe.efi",
        "snponly.efi",
    }
    return int(children[0]), root


def interruptions(binary, host, data, config):
    with vm.plugin(host, binary, data, config) as adapter:
        vm.start_service(host)
        original = host.images
        host.images = data / "missing"
        vm.control(host, "rescan")
        failed = wait_for(host, lambda s: not s["serving"] and not s["library"] and s["problem"])
        vm.assert_ports_released()
        host.images = original
        vm.control(host, "rescan")
        recovered = wait_for(host, lambda s: s["library"])
        assert not recovered["serving"] and recovered["problem"] == failed["problem"]
        vm.start_service(host)
        assert not vm.control(host)["fields"]["problem"]

        pid, root = dnsmasq_child(adapter)
        os.kill(pid, signal.SIGKILL)
        wait_for(host, lambda s: not s["serving"] and "dnsmasq" in (s["problem"] or ""))
        vm.assert_ports_released()
        assert not root.exists()

        vm.start_service(host)
        _, root = dnsmasq_child(adapter)
        # SIGKILL bypasses the SDK's shutdown path. The unprivileged child
        # still has to release its sockets before the plugin can restart.
        adapter.kill()
        adapter.wait(timeout=5)
        try:
            for _ in range(50):
                try:
                    vm.assert_ports_released()
                    break
                except OSError:
                    time.sleep(0.1)
            else:
                raise AssertionError("dnsmasq outlived its plugin")
        finally:
            # The killed plugin could not drop its temporary directory.
            if root.exists():
                shutil.rmtree(root)
    with vm.plugin(host, binary, data, config):
        assert not vm.control(host)["fields"]["serving"]
        vm.assert_ports_released()
    print("MSD recovery, child and plugin crashes, and manual restart passed")


def exercise(binary, host, data, check):
    template = fixture(data)
    config = vm.default_config()
    image = host.images / "中文 ${untrusted}.ISO"
    shutil.copyfile(template, image)
    with vm.plugin(host, binary, data, config):
        fields = vm.control(host)["fields"]
        assert not fields["serving"]
        vm.assert_ports_released()
        config["library"] = fields["library"]["id"]
        original = fields["images"][0]["id"]
        config["selected"] = [original]
    with vm.plugin(host, binary, data, config):
        # Cancelling asynchronous startup must release all service ports.
        vm.control(host, "start_serving")
        wait_for(host, lambda state: state["serving"])
        vm.control(host, "stop_serving")
        vm.assert_ports_released()
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as tftp_port:
            tftp_port.bind(("", 69))
            vm.control(host, "start_serving")
            wait_for(host, lambda state: "UDP port 69" in (state["problem"] or ""))
        vm.assert_ports_released()
        with socket.socket() as busy:
            busy.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            busy.bind(("", 8090))
            busy.listen()
            vm.control(host, "start_serving")
            wait_for(host, lambda state: "TCP port 8090" in (state["problem"] or ""))
        vm.assert_ports_released()
        # Standalone DHCP must not bind the DHCP client port or send discovery packets.
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as client:
            client.bind(("", 68))
            vm.start_service(host)
        check("server", original)
        # A slow SDK response under load should not revoke the same, healthy library.
        host.delay_next_scan = 2.5
        pending = image.with_suffix(".part")
        shutil.copyfile(template, pending)
        pending.replace(image)
        vm.control(host, "rescan")
        state = wait_for(host, lambda s: s["images"] and s["images"][0]["id"] != original)
        assert state["serving"] and not state["images"][0]["published"]
        replacement = state["images"][0]["id"]
        check("hidden", original)
        check("hidden", replacement)
        vm.control(host, "stop_serving")
        vm.assert_ports_released()
        print(
            "Selected versions, delayed IPC, port conflict, isolated DHCP and cancellation passed"
        )
    # Even a stale configuration from the previous plugin must only publish selected IDs.
    config.update(mode="proxy", selected=[replacement], publish="auto")
    with vm.plugin(host, binary, data, config):
        vm.start_service(host)
        check("proxy", replacement)
        image.unlink()
        check("hidden", replacement)
        wait_for(host, lambda state: state["images"] == [])
        shutil.copyfile(template, pending)
        pending.replace(image)
        fields = wait_for(host, lambda s: s["images"])
        assert not fields["images"][0]["published"]
        check("hidden", fields["images"][0]["id"])
        host.images = data / "other"
        host.images.mkdir()
        shutil.copyfile(template, host.images / image.name)
        vm.control(host, "rescan")
        state = wait_for(host, lambda s: s["images"] and s["library"]["id"] != config["library"])
        assert not state["serving"] and not state["images"][0]["published"]
        vm.assert_ports_released()
        vm.control(host, "start_serving")
        wait_for(host, lambda state: "Confirm the current MSD" in (state["problem"] or ""))
        print(
            "Proxy isolation, legacy settings, deletion, revoked URLs and library change passed"
        )
    config.update(library=state["library"]["id"])
    interruptions(binary, host, data, config)
    with vm.plugin(host, binary, data, config):
        vm.start_service(host)
        vm.run("ip", "addr", "del", "192.168.50.1/24", "dev", "pxe0")
        wait_for(host, lambda state: not state["serving"] and state["problem"])
        vm.assert_ports_released()
        print("Interface loss stopped the service and released all ports")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--binary", type=Path, default=Path("target/plugin-fast/release/one-kvm-plugin-pxe")
    )
    args = parser.parse_args()
    vm.prepare_network()
    with (
        tempfile.TemporaryDirectory() as tmp,
        vm.test_host(Path(tmp)) as (host, data),
        client_networks() as check,
    ):
        exercise(args.binary, host, data, check)


if __name__ == "__main__":
    main()
