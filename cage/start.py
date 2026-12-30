"""start.py SHELL LAN REACH NAMES BWRAP-ARGUMENT...: the last step of `cage`. Starts bwrap with an empty network and a gate in front
of the harness, connects that network to the internet from outside, and only then opens the gate. Exits like the harness."""
import ctypes
import fcntl
import ipaddress
import json
import os
import platform
import signal
import socket
import subprocess
import sys

DNS = "169.254.53.53"  # inside; pasta passes questions to it on to the resolver of this machine
PRIVATE = ["0.0.0.0/8", "10.0.0.0/8", "100.64.0.0/10", "169.254.0.0/16", "172.16.0.0/12", "192.0.0.0/24", "192.168.0.0/16",
           "198.18.0.0/15", "224.0.0.0/4", "240.0.0.0/4"]
NS_GET_USERNS = 0xB701  # the user namespace that owns a namespace
# Opens on the word "go" and on nothing else: when start.py dies, the end of the pipe is not a permission.
GATE = 'IFS= read -r word <&"$0" && [ "$word" = go ] || exit 125; eval "exec $0<&-"; exec "$@"'
KEYCTL = {"x86_64": 250, "aarch64": 219}  # number of the system call


opened = False  # the gate: from then on the harness runs, and what goes wrong is no refusal any more


def refuse(why):
    """Say why nothing was started, also in the file the caller named (see `cage`)."""
    print(f"cage: {why}", file=sys.stderr)
    if os.environ.get("CAGE_REFUSAL"):
        with open(os.environ["CAGE_REFUSAL"], "w", encoding="utf-8") as told:
            print(why, file=told)
    sys.exit(125)


def new_keyring():
    """The session keyring is inherited through every namespace: the harness gets an empty one."""
    libc = ctypes.CDLL(None, use_errno=True)
    number = KEYCTL.get(platform.machine())
    if number is None or libc.syscall(number, 1, None) < 0:  # 1 = KEYCTL_JOIN_SESSION_KEYRING, a nameless one
        refuse("cannot give the harness a keyring of its own")


def resolver():
    """The first name server of this machine that is not a stub on its loopback."""
    for path in ("/etc/resolv.conf", "/run/systemd/resolve/resolv.conf"):
        try:
            lines = open(path, encoding="utf-8").read().split("\n")
        except OSError:
            continue
        for words in (line.split() for line in lines):
            if len(words) > 1 and words[0] == "nameserver":
                try:
                    address = ipaddress.ip_address(words[1])
                except ValueError:
                    continue
                if address.version == 4 and not address.is_loopback and not address.is_unspecified:
                    return words[1]
    refuse("no IPv4 name server found")


def addresses(host):
    """The IPv4 addresses of a host that `reach` names. A name that is none ends the start: nothing is opened by guess."""
    return sorted({found[4][0] for found in socket.getaddrinfo(host, None, socket.AF_INET)})


def connect(pid, lan, reach):
    """IPv4 only: a private network has public IPv6 addresses too, which no list of ranges would name."""
    network = f"/proc/{pid}/ns/net"
    held = os.open(network, os.O_RDONLY)
    owner = f"/proc/{os.getpid()}/fd/{fcntl.ioctl(held, NS_GET_USERNS)}"
    os.close(held)
    quiet = {"stdin": subprocess.DEVNULL, "stdout": subprocess.DEVNULL, "env": {"PATH": os.environ["PATH"]}}
    subprocess.run(["pasta", "--config-net", "-4", "--no-map-gw", "-t", "none", "-u", "none", "-T", "none", "-U", "none",
                    "--dns-forward", DNS, "--dns-host", resolver(), "--quiet", "--userns", owner, "--netns", network],
                   check=True, **quiet)
    inside = ["nsenter", f"--user={owner}", f"--net={network}", "--preserve-credentials", "ip", "-4"]

    def ip(*words):
        return subprocess.run([*inside, *words], check=True, stderr=subprocess.PIPE, **{**quiet, "stdout": subprocess.PIPE}).stdout

    routes = json.loads(ip("-j", "route"))
    default = next(r for r in routes if r["dst"] == "default")
    way = ["dev", default["dev"]] + (["via", default["gateway"], "onlink"] if "gateway" in default else [])
    ip("route", "replace", "default", *way)
    ip("route", "add", DNS + "/32", *way)
    # pasta connects from this machine: every address of it is closed one by one, public ones too.
    here = subprocess.run(["ip", "-4", "-j", "addr"], check=True, **{**quiet, "stdout": subprocess.PIPE}).stdout
    own = {a["local"] for link in json.loads(here) for a in link.get("addr_info", [])}
    for address in own:
        ip("route", "replace", "unreachable", address + "/32")
    if lan:
        return
    for r in routes:
        if r["dst"] != "default":
            ip("route", "del", r["dst"], "dev", r["dev"])
    for net in PRIVATE:
        ip("route", "add", "unreachable", net)
    # One address each, which wins over its closed network. The rest of that network stays closed.
    for host in reach:
        for address in addresses(host):
            if address in own or ipaddress.ip_address(address).is_loopback:
                raise ValueError(f"reach names this machine: {host}")
            ip("route", "replace", address + "/32", *way)


def main():
    global opened
    shell, lan, reach, names, args = sys.argv[1], sys.argv[2] == "1", sys.argv[3].split(), sys.argv[4].split(), sys.argv[5:]
    new_keyring()
    info, info_child = os.pipe()
    go_child, go = os.pipe()
    dns = os.memfd_create("resolv.conf")
    os.write(dns, f"nameserver {DNS}\n".encode())
    os.lseek(dns, 0, os.SEEK_SET)
    target = os.path.realpath("/etc/resolv.conf")
    cut = args.index("--")
    command = ["bwrap", "--info-fd", str(info_child), *args[:cut], "--ro-bind-data", str(dns), target,
               "--", shell, "-c", GATE, str(go_child), *args[cut + 1:]]
    # Only the named variables and no other open file reach the harness.
    env = {n: os.environ[n] for n in names if n in os.environ}
    child = subprocess.Popen(command, env=env, pass_fds=(info_child, go_child, dns))
    for number in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(number, lambda n, _: child.send_signal(n))
    for fd in (info_child, go_child, dns):
        os.close(fd)
    text = b""
    while b"}" not in text:
        part = os.read(info, 4096)
        if not part:
            child.wait()
            refuse("bwrap did not start")
        text += part
    inner = json.loads(text)["child-pid"]
    try:
        connect(inner, lan, reach)
    except (subprocess.CalledProcessError, StopIteration, OSError, ValueError, KeyError) as e:
        os.close(go)  # the gate reads the end of the pipe and leaves; nothing of the harness has run
        child.wait()
        said = getattr(e, "stderr", None) or b""
        refuse(f"no network for the cage: {said.decode(errors='replace').strip() or e}")
    opened = True
    try:
        os.write(go, b"go\n")
    except BrokenPipeError:
        pass  # stopped meanwhile: the status says so
    os.close(go)
    status = child.wait()
    sys.exit(status if status >= 0 else 128 - status)


try:
    main()
except Exception as e:  # a fault of ours before the gate opened must not look like a harness that failed
    if opened:
        raise
    refuse(f"{type(e).__name__}: {e}")
