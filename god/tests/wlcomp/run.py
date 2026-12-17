"""Композитор wlcomp без экрана: собрать headless-бэкенд и клиента, проверить окно, ввод и пиксели.

Запуск: python3 god/tests/wlcomp/run.py (нужны clang и libwayland). Всё создаётся во временном каталоге.
"""
from pathlib import Path
import os
import subprocess
import tempfile
import time

repo = Path(__file__).resolve().parents[3]
src, tests = repo / 'app/src/main/cpp/wlcomp', repo / 'god/tests/wlcomp'
prefix = os.environ.get('PREFIX', '/usr')
include, libs = ['-I', str(src), '-I', f'{prefix}/include'], ['-L', f'{prefix}/lib']
W, H = 540, 960

# короткий каталог: путь Unix-сокета ограничен 108 байтами
base = Path(prefix) / 'tmp'
with tempfile.TemporaryDirectory(prefix='wlt-', dir=base if base.is_dir() else None) as tmp:
    out = Path(tmp)
    run = lambda *a: subprocess.run([str(x) for x in a], check=True)
    run('clang', '-x', 'c', '-O1', '-w', '-c', *include, src / 'xdg-shell-protocol.c', '-o', out / 'xdg.o')
    run('clang++', '-std=c++17', '-O1', '-w', *include, tests / 'headless.cpp', src / 'wlc.cpp', out / 'xdg.o',
        '-o', out / 'headless', *libs, '-lwayland-server')
    run('clang', '-O1', '-w', '-I', tests, *include, tests / 'client.c', out / 'xdg.o', '-o', out / 'client',
        *libs, '-lwayland-client')
    env = dict(os.environ, XDG_RUNTIME_DIR=tmp)
    head = subprocess.Popen([str(out / 'headless'), tmp, '5', str(out / 'out.ppm'), str(W), str(H), '1',
                             '2000:m:100:100', '2300:d', '2500:u', '2800:c:a'],
                            env=env, stderr=subprocess.PIPE, text=True)
    client = None
    try:
        for _ in range(200):
            if (out / 'wayland-0').exists():
                break
            time.sleep(0.02)
        client_log = out / 'client.log'
        with client_log.open('w') as log:
            # клиент живёт дольше композитора, чтобы его окно попало в итоговый кадр
            client = subprocess.Popen([str(out / 'client'), '12'], env=env, stdout=log, stderr=subprocess.STDOUT)
        head_log = head.communicate(timeout=30)[1]
    finally:
        for process in (client, head):
            if process and process.poll() is None:
                process.kill()
                process.wait()
    events = client_log.read_text()
    print(head_log + events)
    assert head.returncode == 0, f'headless: код {head.returncode}'
    assert 'windows: 1' in head_log, 'окно клиента не попало в кадр'
    for line in [f'toplevel configure {W}x{H}', 'pointer enter 100,100', 'pointer button 110 state 1',
                 'pointer button 110 state 0', 'key 30 state 1', 'key 30 state 0']:
        assert line in events, f'клиент не получил: {line}'
    header, size, depth, pixels = (out / 'out.ppm').read_bytes().split(b'\n', 3)
    assert (header, size, depth, len(pixels)) == (b'P6', f'{W} {H}'.encode(), b'255', W * H * 3), 'неверный PPM'
    colors = [pixels[i:i + 3] for i in range(0, len(pixels), 3)]
    blue, green = colors.count(bytes.fromhex('2f6bff')), colors.count(bytes.fromhex('1e9e5a'))
    white = colors.count(b'\xff\xff\xff')
    print(f'пиксели: синих {blue}, зелёных {green}, белых {white}')
    assert green > W * H // 5 and blue == 0, 'после клика клиент должен был перекрасить окно в зелёный'
    assert white > 1000, 'нет белой рамки окна'
    print('PASS: окно, указатель, клик, клавиша и перерисовка дошли до кадра')
