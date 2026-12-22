#!/usr/bin/env python3
"""Run with unshare --net. Requires Linux, root, KVM, QEMU, iproute2 and OVMF."""

import argparse
import contextlib
import http.server
import json
import os
import socket
import subprocess
import tempfile
import threading
import time
import urllib.request
from pathlib import Path

http_client = urllib.request.build_opener(urllib.request.ProxyHandler({}))


def run(*args):
    subprocess.run(args, check=True)


class Host(http.server.BaseHTTPRequestHandler):
    def respond(self, data):
        assert self.headers["Authorization"] == "Bearer pxe-test"
        self.send_response(200)
        self.end_headers()
        self.wfile.write(json.dumps(data).encode())

    def do_GET(self):
        assert self.path == "/v1/images"
        if delay := getattr(self.server, "delay_next_scan", 0):
            self.server.delay_next_scan = 0
            time.sleep(delay)
        self.respond(str(self.server.images))

    def do_POST(self):
        assert self.path == "/v1/ready"
        self.server.plugin = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.respond(None)

    def log_message(self, *args):
        pass


def control(host, action=None):
    path = f"/actions/{action}" if action else "/health"
    request = urllib.request.Request(
        f"http://127.0.0.1:{host.plugin}{path}",
        data=b"" if action else None,
        headers={"Authorization": "Bearer pxe-test"},
    )
    try:
        with http_client.open(request, timeout=12) as response:
            return json.load(response)
    except urllib.error.HTTPError as error:
        raise RuntimeError(error.read()) from error


@contextlib.contextmanager
def plugin(host, binary, data, config, *, stderr=None):
    host.plugin = None
    settings = data / "config.json"
    settings.write_text(json.dumps(config))
    env = dict(
        os.environ,
        ONE_KVM_TOKEN="pxe-test",
        ONE_KVM_DATA=str(data),
        ONE_KVM_CONFIG=str(settings),
        ONE_KVM_IPC=f"http://127.0.0.1:{host.server_port}",
    )
    process = subprocess.Popen([binary], env=env, stdin=subprocess.PIPE, stderr=stderr)
    try:
        for _ in range(100):
            if host.plugin and control(host)["fields"]["library"]:
                break
            assert process.poll() is None
            time.sleep(0.1)
        else:
            raise RuntimeError("Plugin did not finish its first scan")
        yield process
    finally:
        process.stdin.close()
        process.wait(timeout=5)


@contextlib.contextmanager
def router(data):
    with subprocess.Popen(["unshare", "--net", "sleep", "infinity"]) as namespace:
        try:
            time.sleep(0.2)
            ns = ["nsenter", "-t", str(namespace.pid), "-n"]
            run(
                "ip",
                "link",
                "add",
                "router0",
                "type",
                "veth",
                "peer",
                "name",
                "lan0",
                "netns",
                str(namespace.pid),
            )
            run("ip", "link", "set", "router0", "master", "pxe0", "up")
            run(*ns, "ip", "addr", "add", "192.168.50.2/24", "dev", "lan0")
            run(*ns, "ip", "link", "set", "lan0", "up")
            with subprocess.Popen(
                ns
                + [
                    "dnsmasq",
                    "-d",
                    "--conf-file=/dev/null",
                    "--port=0",
                    "--interface=lan0",
                    "--bind-interfaces",
                    f"--dhcp-leasefile={data}/router.leases",
                    "--dhcp-range=192.168.50.40,192.168.50.60,1h",
                ]
            ) as dhcp:
                try:
                    time.sleep(0.3)
                    assert dhcp.poll() is None
                    yield
                finally:
                    dhcp.terminate()
        finally:
            namespace.terminate()


def monitor(path, command):
    with socket.socket(socket.AF_UNIX) as sock:
        sock.settimeout(60)
        sock.connect(str(path))
        greeting = b""
        while not greeting.endswith(b"(qemu) "):
            part = sock.recv(4096)
            if not part:
                raise RuntimeError("Monitor disconnected")
            greeting += part
        sock.sendall((command + "\n").encode())
        result = b""
        while not result.endswith(b"(qemu) "):
            chunk = sock.recv(16384)
            if not chunk:
                break
            result += chunk


@contextlib.contextmanager
def virtual_tpm(output, data, cmd):
    """Attach a new TPM 2.0 to a test VM and keep its state with the disk."""
    state = output / "tpm"
    state.mkdir(mode=0o700)
    ctrl = data / "swtpm.sock"
    with subprocess.Popen(
        [
            "swtpm",
            "socket",
            "--tpm2",
            "--tpmstate",
            f"dir={state}",
            "--ctrl",
            f"type=unixio,path={ctrl}",
            "--terminate",
        ]
    ) as tpm:
        try:
            for _ in range(100):
                if tpm.poll() is not None:
                    raise RuntimeError("swtpm failed to start")
                if ctrl.is_socket():
                    break
                time.sleep(0.05)
            else:
                raise RuntimeError("swtpm socket timeout")
            cmd += [
                "-chardev",
                f"socket,id=chrtpm,path={ctrl}",
                "-tpmdev",
                "emulator,id=tpm0,chardev=chrtpm",
                "-device",
                "tpm-crb,tpmdev=tpm0",
            ]
            yield
        finally:
            tpm.terminate()


def boot(args, host, data, log):
    mon = data / "monitor"
    cmd = [
        "qemu-system-x86_64",
        "-enable-kvm",
        "-cpu",
        "host",
        "-m",
        str(args.memory),
        "-smp",
        "2",
        "-display",
        "none",
        "-boot",
        "order=c,once=n" if args.disk else "order=n",
        "-monitor",
        f"unix:{mon},server=on,wait=off",
        "-netdev",
        "tap,id=lan,ifname=tap0,script=no,downscript=no",
        "-serial",
        f"file:{args.output}/serial.log",
    ]
    windows = args.select in ("windows", "winpe")
    if windows:
        # Stock Windows setup media has inbox AHCI and Intel NIC drivers.
        cmd += ["-machine", "q35", "-device", "qemu-xhci", "-device", "usb-tablet"]
    if not args.select:
        cmd += [
            "-object",
            f"filter-dump,id=trace,netdev=lan,file={args.output}/boot.pcap,maxlen=600",
        ]
    if args.disk:
        disk = args.output / "test.qcow2"
        if disk.exists():
            raise RuntimeError("Test disk already exists")
        run("qemu-img", "create", "-f", "qcow2", disk, "80G" if windows else "30G")
        interface = "ide" if windows else "virtio"
        cmd += ["-drive", f"file={disk},format=qcow2,if={interface}"]
    if args.uefi:
        vars_file = (args.output if args.disk else data) / "vars.fd"
        vars_file.write_bytes(Path("/usr/share/OVMF/OVMF_VARS_4M.fd").read_bytes())
        cmd += [
            "-drive",
            "if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd",
            "-drive",
            f"if=pflash,format=raw,file={vars_file}",
            "-device",
            "e1000e,netdev=lan" if windows else "virtio-net-pci,netdev=lan,romfile=",
        ]
    else:
        rom = f",romfile={args.rom}" if args.rom else ""
        cmd += ["-device", f"e1000,netdev=lan{rom}"]
    print("Monitor:", mon, flush=True)
    with (
        virtual_tpm(args.output, data, cmd) if args.tpm else contextlib.nullcontext(),
        subprocess.Popen(cmd) as vm,
    ):
        try:
            menu_ip = None
            saw_payload = False
            for tick in range(args.seconds):
                time.sleep(1)
                if (args.output / "done").exists():
                    break
                if args.disk and vm.poll() == 0:
                    break
                assert vm.poll() is None
                fields = control(host)["fields"]
                for line in log:
                    print(line, end="", flush=True)
                    _, marker, request = line.partition(": HTTP ")
                    if not marker:
                        continue
                    ip, resource, *_ = request.split()
                    if resource == "menu.ipxe" and not menu_ip:
                        menu_ip = ip
                        if args.select:
                            time.sleep(0.6)
                            visible = [row["kind"] for row in fields["images"] if row["published"]]
                            monitor(mon, f"screendump {args.output}/menu.ppm")
                            for _ in range(visible.index(args.select) + 1):
                                monitor(mon, "sendkey down")
                                time.sleep(0.3)
                            monitor(mon, "sendkey ret")
                    if resource.endswith((".iso", ".squashfs", ".sfs", ".wim")):
                        if not args.proxy:
                            assert ip == menu_ip, "Installer and iPXE used different leases"
                        saw_payload = True
                if not fields["serving"]:
                    raise RuntimeError(fields)
                if tick % (5 if tick < 90 else 20) == 4:
                    monitor(mon, f"screendump {args.output}/{tick + 1}.ppm")
            assert menu_ip, "Menu was never requested"
            if args.select:
                assert saw_payload, "No payload request"
        finally:
            vm.terminate()


def start_service(host):
    control(host, "start_serving")
    for _ in range(120):
        fields = control(host)["fields"]
        if fields["problem"]:
            raise RuntimeError(fields["problem"])
        if fields["url"]:
            return
        time.sleep(0.1)
    raise RuntimeError("Service startup timeout")


def prepare_network():
    if socket.if_nameindex() != [(1, "lo")] or os.stat("/proc/self/ns/net") == os.stat(
        "/proc/1/ns/net"
    ):
        raise SystemExit("Run in a fresh network namespace using unshare --net")
    run("ip", "link", "set", "lo", "up")
    run("ip", "link", "add", "pxe0", "type", "bridge")
    run("ip", "addr", "add", "192.168.50.1/24", "dev", "pxe0")
    run("ip", "link", "set", "pxe0", "up")


def default_config():
    manifest = json.loads(Path(__file__).resolve().parents[1].joinpath("manifest.json").read_text())
    config = {field["key"]: field["default"] for field in manifest["config_schema"]}
    config.update(
        interface="pxe0 192.168.50.1/24",
        mode="server",
        pool_start="192.168.50.100",
        pool_end="192.168.50.150",
    )
    return config


@contextlib.contextmanager
def test_host(images):
    with (
        tempfile.TemporaryDirectory() as tmp,
        http.server.HTTPServer(("127.0.0.1", 0), Host) as host,
    ):
        data = Path(tmp)
        host.images = images.resolve(strict=True)
        threading.Thread(target=host.serve_forever, daemon=True).start()
        try:
            yield host, data
        finally:
            host.shutdown()


def assert_ports_released():
    for port in (67, 69, 4011):
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
            s.bind(("", port))
    for port in (8090, 445):
        with socket.socket() as s:
            s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            s.bind(("", port))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--binary", type=Path, default=Path("target/plugin-fast/release/one-kvm-plugin-pxe")
    )
    parser.add_argument("--images", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--uefi", action="store_true")
    parser.add_argument("--tpm", action="store_true", help="Add a new TPM 2.0 using swtpm")
    parser.add_argument("--proxy", action="store_true")
    parser.add_argument(
        "--single-lease", action="store_true", help="Limit the DHCP pool to one address"
    )
    parser.add_argument("--efi", choices=["snponly.efi", "ipxe.efi"], default="snponly.efi")
    parser.add_argument("--seconds", type=int, default=35)
    parser.add_argument("--rom", type=Path)
    parser.add_argument("--select", choices=["ubuntu", "debian", "rescue", "windows", "winpe"])
    parser.add_argument(
        "--disk", action="store_true", help="Attach a new empty test disk for manual installation"
    )
    parser.add_argument("--memory", type=int, default=1024)
    args = parser.parse_args()
    if args.tpm and (not args.uefi or args.select != "windows"):
        parser.error("--tpm requires --uefi --select windows")
    args.output = args.output.resolve()
    args.output.mkdir(exist_ok=True, parents=True)
    if any(
        (args.output / name).exists()
        for name in ("serial.log", "boot.pcap", "vars.fd", "test.qcow2", "done")
    ):
        raise SystemExit("Choose a fresh output directory for each VM")
    prepare_network()
    run("ip", "tuntap", "add", "dev", "tap0", "mode", "tap")
    run("ip", "link", "set", "tap0", "master", "pxe0", "up")
    config = default_config()
    config["efi"] = args.efi
    if args.single_lease:
        config["pool_end"] = config["pool_start"]
    with test_host(args.images) as (host, data):
        with plugin(host, args.binary, data, config):
            state = control(host)["fields"]
            print(state, flush=True)
            assert not state["serving"]
            config["library"] = state["library"]["id"]
            config["selected"] = [row["id"] for row in state["images"] if row.get("title")]
        with router(data) if args.proxy else contextlib.nullcontext():
            if args.proxy:
                config.update(mode="proxy")
            log_path = args.output / "plugin.log"
            with (
                log_path.open("w") as writer,
                log_path.open() as reader,
                plugin(host, args.binary, data, config, stderr=writer),
            ):
                start_service(host)
                boot(args, host, data, reader)
                control(host, "stop_serving")
                assert not control(host)["fields"]["serving"]
                assert_ports_released()
                print("Ports released")


if __name__ == "__main__":
    main()
