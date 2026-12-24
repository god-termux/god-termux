"""Type into the real Editor with the real Rust code inside an Android VM."""
import os
import subprocess
import sys
import tempfile
from pathlib import Path

app = Path(__file__).resolve().parents[1]
sdk = Path.home() / 'android-sdk/platforms/android-36/android.jar'


def run(*args):
    subprocess.run(args, cwd=app, check=True)


def compiles(out):
    run('bash', 'compile-java.sh', out)


def ime(out):
    target = Path(os.environ.get('CARGO_TARGET_DIR', app / 'target/jni-test'))
    subprocess.run(['cargo', 'build', '--offline', '--manifest-path', app / 'tests/jni/Cargo.toml'],
                   env={**os.environ, 'CARGO_TARGET_DIR': str(target)}, check=True)
    classes = out / 'classes'
    classes.mkdir()
    run('javac', '-classpath', sdk, '-d', classes, 'Rust.java', 'Editor.java',
        'tests/EditorTest.java', 'tests/IntakeTest.java', 'tests/HeadlessTest.java')
    run('d8', '--min-api', '28', '--lib', sdk, '--output', out, *sorted(classes.rglob('*.class')))
    library = out / 'libterminal_demo.so'
    run('llvm-strip', '-o', library, target / 'debug/libterminal_demo.so')

    env = {**os.environ, 'LD_LIBRARY_PATH': str(out),
           'CLASSPATH': f'{out}/classes.dex:/system/framework/android.test.mock.jar'}
    env.pop('LD_PRELOAD', None)
    (out / 'classes.dex').chmod(0o444)
    result = subprocess.run(['timeout', '60', '/system/bin/app_process', '/system/bin', 'dev.gpui.mobile.HeadlessTest'],
                            env=env, capture_output=True, text=True)
    print(result.stderr, end='', file=sys.stderr)
    print(result.stdout, end='')
    if result.returncode or 'PASS: Android input' not in result.stdout.splitlines():
        sys.exit('Android input test failed or produced no completion marker')


with tempfile.TemporaryDirectory(prefix='app-rust-java-') as path:
    {'compile': compiles, 'ime': ime}[sys.argv[1]](Path(path))
