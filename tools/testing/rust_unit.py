"""cargo test для app-rust с теми же параметрами, что в app-rust/README.md.

Без подготовленного рендерера и gpui-mobile тест пропускается (код 77): сам ./test ничего не скачивает.
Первая сборка тестового профиля долгая (десятки минут на телефоне), дальше берётся из кэша.
"""
import os
import shutil
import sys
from pathlib import Path

app = Path('app-rust').resolve()
cache = Path('god/tests/render/gpui/target').resolve()
renderer = cache / 'gpui-pre-wgpu-0.3.12'
for need in (renderer / 'Cargo.toml', app / 'target/mobile/Cargo.toml'):
    if not need.is_file():
        print(f'SKIP: нет {need}; сначала выполните app-rust/prepare.sh')
        sys.exit(77)
if not shutil.which('cargo'):
    print('SKIP: нет cargo')
    sys.exit(77)
os.chdir(app)
os.environ.update(CARGO_TARGET_DIR=str(cache), RUSTC_WRAPPER='')
os.execvp('cargo', ['cargo', 'test', '-j3', '--locked', '--offline', '--release', '--lib',
                    '--config', f'paths=["{renderer}"]'])
