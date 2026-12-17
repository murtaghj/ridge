"""Exercise the real launcher under a disposable terminal with a broken local server."""
import os
import pathlib
import pty
import socket
import subprocess
import sys
import tempfile
import termios

FAKE = r"""
import base64, os, pathlib, signal, socket, sys, termios, time, tty
home = pathlib.Path(os.environ['HOME'])
mode = os.environ['MODE']
if sys.argv[1:] == ['--version']:
    if mode == 'slow':
        time.sleep(12)
    print({'future': 'codex-cli 0.999.0', 'bad-version': 'unrecognized'}.get(mode, 'codex-cli 0.177.3'))
elif sys.argv[1:] == ['--help']:
    print('unavailable' if mode == 'no-remote' else 'unix://PATH')
elif sys.argv[1] == '--remote':
    rpc = pathlib.Path(sys.argv[2].removeprefix('unix://'))
    assert home.resolve() in rpc.parents
    assert rpc.parent.stat().st_mode & 0o777 == 0o700
    (home / 'remote').touch()
    if mode == 'early-exit':
        sys.exit(2)
    def stop(*unused):
        (home / 'term').touch()
        sys.exit(0)
    signal.signal(signal.SIGTERM, stop)
    tty.setraw(0)
    conn = socket.socket(socket.AF_UNIX)
    conn.connect(sys.argv[2].removeprefix('unix://'))
    if os.environ['MODE'] == 'handshake':
        conn.sendall(b'bad handshake\r\n\r\n')
    else:
        key = base64.b64encode(os.urandom(16))
        conn.sendall(b'GET / HTTP/1.1\r\nHost: localhost\r\nConnection: Upgrade\r\n'
                     b'Upgrade: websocket\r\nSec-WebSocket-Version: 13\r\n'
                     b'Sec-WebSocket-Key: ' + key + b'\r\n\r\n')
        if mode in ('active', 'protocol'):
            assert b'101' in conn.recv(4096)
            def send(payload):
                conn.sendall(bytes([129, 128 + len(payload)]) + bytes(4) + payload)
            send(b'{"id":"init","method":"initialize","params":{}}')
            if mode == 'active':
                assert b'userAgent' in conn.recv(4096)
                send(b'{"id":1,"method":"thread/start","params":{}}')
    time.sleep(12)
elif sys.argv[1] == 'app-server':
    assert not {'RIDGE_SOCKET', 'RIDGE_PANE', 'RIDGE_MEMORY_V1', 'RIDGE_AWARENESS_V1', 'RIDGE_BIN'} & os.environ.keys()
    print('private diagnostic', file=sys.stderr)
    if mode in ('active', 'protocol'):
        assert 'initialize' in sys.stdin.readline()
        if mode == 'protocol':
            print('{"id":"init","result":{"changed":true}}', flush=True)
            time.sleep(12)
        print('{"id":"init","result":{"userAgent":"codex/0.177.3","platformFamily":"unix"}}', flush=True)
        assert 'thread/start' in sys.stdin.readline()
        print('{"id":1,"result":{"thread":{"id":"fixture-session"}}}', flush=True)
    sys.exit(1)
else:
    assert sys.argv[1:] == ['--no-alt-screen']
    assert termios.tcgetattr(0)[3] & termios.ICANON
    (home / 'standalone').touch()
"""

preflight = ('future', 'bad-version', 'no-remote', 'slow', 'offline')
for mode in (*preflight, 'early-exit', 'protocol', 'handshake', 'crash', 'active'):
    with tempfile.TemporaryDirectory(dir='/tmp') as tmp, socket.socket(socket.AF_UNIX) as listener:
        home = pathlib.Path(tmp)
        fake = home / 'codex'
        fake.write_text('#!' + sys.executable + '\n' + FAKE)
        fake.chmod(0o700)
        path = str(home / f'ridge-{os.getpid()}.sock')
        if mode != 'offline':
            listener.bind(path)
            listener.listen()
        env = dict(HOME=tmp, PATH=tmp + ':/usr/bin:/bin', RIDGE_PANE='1', RIDGE_SOCKET=path,
                   RIDGE_MEMORY_V1=path, RIDGE_AWARENESS_V1=path, RIDGE_BIN=sys.argv[1], MODE=mode)
        master, slave = pty.openpty()
        try:
            original = termios.tcgetattr(slave)
            result = subprocess.run([sys.argv[1], 'codex','--no-alt-screen'], env=env, cwd=tmp,
                                    stdin=slave, stdout=slave, stderr=slave, timeout=8)
            restored = termios.tcgetattr(slave)
            # macOS sets PENDIN when returning to canonical input. It is
            # kernel bookkeeping, cleared by the next read from the slave.
            for attrs in (restored, original):
                attrs[3] &= ~getattr(termios, 'PENDIN', 0)
            assert restored == original, 'terminal left in raw mode'
            if mode == 'active':
                assert result.returncode == 1 and not (home / 'standalone').exists(), mode
            else:
                assert result.returncode == 0 and (home / 'standalone').exists(), mode
            if mode in preflight:
                assert not (home / 'remote').exists(), mode
            elif mode != 'early-exit':
                assert (home / 'term').exists(), 'child got no chance to clean up'
            os.set_blocking(master, False)
            output = os.read(master, 65536)
            assert b'standalone' in output and b'private diagnostic' not in output, output
            if mode == 'active':
                assert b'codex resume fixture-session' in output, output
            elif mode == 'future':
                assert b'0.999.0' in output and b'integration is off' in output, output
            elif mode == 'protocol':
                assert b'incompatible' in output and b'integration is off' in output, output
        finally:
            os.close(slave)
            os.close(master)
