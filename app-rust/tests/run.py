"""Build isolated app-rust Java tests. Only the opt-in device group runs as Android shell."""
import base64
import subprocess
import sys
import tempfile
from pathlib import Path

app = Path(__file__).resolve().parents[1]
sdk = Path.home() / 'android-sdk/platforms/android-36/android.jar'
shell = ['dsu', '--no-autoadb', '-c']


def run(*args):
    subprocess.run(args, cwd=app, check=True)


def keys(out):
    run('bash', 'compile-java.sh', out, 'tests/HardwareKeyTest.java')
    run('java', '-cp', f'{out}/classes:{sdk}', 'dev.gpui.mobile.HardwareKeyTest')


def ime(out):
    available = subprocess.run(shell + ['test -r /system/framework/android.test.mock.jar && echo READY'],
                               capture_output=True, text=True, timeout=20)
    if available.returncode or 'READY' not in available.stdout.splitlines():
        print('SKIP: нужен активный канал dsu и /system/framework/android.test.mock.jar')
        sys.exit(77)
    classes = out / 'classes'
    classes.mkdir()
    run('javac', '-classpath', sdk, '-d', classes, 'DraftEditText.java',
        'tests/DraftEditTextTest.java', 'tests/HeadlessInputTest.java')
    run('d8', '--min-api', '28', '--lib', sdk, '--output', out, *sorted(classes.rglob('*.class')))

    # The shell UID cannot read Termux private files. Only transfer the small test DEX.
    payload = base64.b64encode((out / 'classes.dex').read_bytes()).decode('ascii')
    script = f"""set -e
dir=$(mktemp -d /data/local/tmp/draft-test.XXXXXX)
trap 'unlink "$dir/test.dex"; rmdir "$dir"' EXIT
echo '{payload}' | base64 -d > "$dir/test.dex"
chmod 444 "$dir/test.dex"
CLASSPATH="$dir/test.dex:/system/framework/android.test.mock.jar" timeout 30 \
    /system/bin/app_process /system/bin dev.gpui.mobile.HeadlessInputTest
"""
    result = subprocess.run(shell + [script], capture_output=True, text=True)
    print(result.stderr, end='', file=sys.stderr)
    print(result.stdout, end='')
    if result.returncode or 'PASS: Android draft input' not in result.stdout.splitlines():
        sys.exit('Android input test failed or produced no completion marker')


with tempfile.TemporaryDirectory(prefix='app-rust-java-') as path:
    {'keys': keys, 'ime': ime}[sys.argv[1]](Path(path))
