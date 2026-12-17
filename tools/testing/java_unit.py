"""JUnit-тесты Java-модуля без Gradle и NDK: java_unit.py MAIN_SRC TEST_SRC.

Gradle в этом дереве не настраивается без NDK, поэтому повторяем то, что делает AGP для unit-тестов:
javac по android.jar и запуск на "mockable" android.jar (аналог unitTests.returnDefaultValues = true).
Зависимости берутся из кэша Gradle; если чего-то нет, тест пропускается (код 77).
"""
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

MOCK = '''import com.android.builder.testing.MockableJarGenerator;
public class Mock { public static void main(String[] a) throws Exception {
  new MockableJarGenerator(true).createMockableJar(new java.io.File(a[0]), new java.io.File(a[1])); } }
'''


def skip(message):
    print(f'SKIP: {message}')
    sys.exit(77)


def version(path):
    return [int(n) for n in re.findall(r'\d+', path.name)]


def jar(cache, group, artifact):
    found = [p for p in (cache / group / artifact).rglob('*.jar')
             if re.match(rf'{re.escape(artifact)}-\d', p.name) and not p.name.endswith('-sources.jar')]
    if not found:
        skip(f'в кэше Gradle нет {group}:{artifact}')
    return max(found, key=version)


def java(*args):
    subprocess.run([str(a) for a in args], check=True)


main_src, test_src = Path(sys.argv[1]), Path(sys.argv[2])
home = Path.home()
sdk = Path(os.environ.get('ANDROID_HOME', home / 'android-sdk'))
platforms = [p for p in sdk.glob('platforms/android-*/android.jar')]
if not platforms:
    skip(f'нет android.jar в {sdk}')
android = max(platforms, key=lambda p: version(p.parent))
cache = Path(os.environ.get('GRADLE_USER_HOME', home / '.gradle')) / 'caches/modules-2/files-2.1'
deps = [jar(cache, 'junit', 'junit'), jar(cache, 'org.hamcrest', 'hamcrest-core'),
        jar(cache, 'androidx.annotation', 'annotation-jvm')]

store = Path('.test-results/cache').resolve()
store.mkdir(parents=True, exist_ok=True)
mock = store / f'mockable-{android.parent.name}.jar'
with tempfile.TemporaryDirectory(prefix='java-unit-') as tmp:
    out = Path(tmp)
    if not mock.is_file():
        tool = os.pathsep.join(str(jar(cache, g, a)) for g, a in [
            ('com.android.tools.build', 'builder'), ('org.ow2.asm', 'asm'), ('org.ow2.asm', 'asm-tree'),
            ('com.google.guava', 'guava')])
        (out / 'Mock.java').write_text(MOCK)
        java('javac', '-d', out / 'gen', '-cp', tool, out / 'Mock.java')
        partial = out / 'mock.jar'
        java('java', '-cp', f'{out / "gen"}{os.pathsep}{tool}', 'Mock', android, partial)
        os.replace(partial, mock) if partial.stat().st_dev == store.stat().st_dev else mock.write_bytes(partial.read_bytes())

    compile_cp = os.pathsep.join(map(str, [android, *deps]))
    sources = sorted([*main_src.rglob('*.java'), *test_src.rglob('*.java')])
    java('javac', '-nowarn', '-encoding', 'utf-8', '-d', out / 'classes', '-cp', compile_cp, *sources)
    classes = []
    for source in sorted(test_src.rglob('*.java')):
        text = source.read_text(encoding='utf-8')
        if re.search(r'@Test\b|extends \w*TestCase\b', text) and not re.search(r'\babstract\s+class\b', text):
            classes.append('.'.join(source.relative_to(test_src).with_suffix('').parts))
    if not classes:
        print(f'в {test_src} не найдено тестовых классов')
        sys.exit(1)
    run_cp = os.pathsep.join(map(str, [out / 'classes', *deps, mock]))
    sys.exit(subprocess.run(['java', '-cp', run_cp, 'org.junit.runner.JUnitCore', *classes]).returncode)
