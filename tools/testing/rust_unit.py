"""cargo test для app-rust с теми же параметрами, что в app-rust/README.md.

Библиотеки берутся из app-rust/vendor/. Сам ./test ничего не скачивает (cargo --offline).
Первая сборка тестового профиля долгая (десятки минут на телефоне), дальше берётся из кэша.
"""
import os
import shutil
import subprocess
import sys
from pathlib import Path

app = Path('app-rust').resolve()
if not shutil.which('cargo'):
    print('SKIP: нет cargo')
    sys.exit(77)
os.chdir(app)
# Отдельный каталог: общий с build-native.sh заставляет Cargo пересобирать зависимости приложения.
os.environ['CARGO_TARGET_DIR'] = str(app / 'target/cargo-test')
args = ['cargo', 'test', '-j3', '--locked', '--offline', '--release', '--lib']
if sys.argv[1:] == ['--bootstrap']:
    status = subprocess.run([sys.executable, 'prepare-bootstrap.py', '--offline']).returncode
    if status:
        sys.exit(status)
    args.extend(['bootstrap::tests::full_offline_install_and_refresh', '--', '--ignored', '--exact'])
os.execvp('cargo', args)
