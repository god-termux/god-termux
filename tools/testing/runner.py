"""Регистрация в CTest, запуск и сохранение результатов."""
import datetime
import fcntl
import json
import os
import subprocess
import sys
import xml.etree.ElementTree as ET
from pathlib import Path

from registry import ConfigError, git

RESULTS = '.test-results'
KEEP_RUNS = 30


class InfraError(Exception):
    pass


def platform_name():
    if 'com.termux' in os.environ.get('PREFIX', ''):
        return 'termux'
    return 'linux' if sys.platform.startswith('linux') else sys.platform


def results_dir(root):
    path = root / RESULTS
    path.mkdir(exist_ok=True)
    (path / '.gitignore').write_text('*\n')  # результаты и кэши не должны попадать в Git
    return path


def _bracket(value):
    level = '='
    while f']{level}]' in value or value.endswith(']' + level):
        level += '='
    return f'[{level}[{value}]{level}]'


def _register(root, build, tests):
    """Пишет манифест команд и список add_test, затем настраивает CMake."""
    build.mkdir(exist_ok=True)
    manifest = build / 'manifest.json'
    manifest.write_text(json.dumps({t['name']: t for t in tests}, ensure_ascii=False, indent=1), encoding='utf-8')
    exec_test = Path(__file__).with_name('exec_test.py')
    lines = []
    for t in tests:
        name = _bracket(t['name'])
        command = ' '.join(_bracket(str(a)) for a in (sys.executable, exec_test, manifest, t['name']))
        serial = ' RUN_SERIAL TRUE' if t.get('serial') else ''
        lines.append(f'add_test(NAME {name} COMMAND {command})\n'
                     f'set_tests_properties({name} PROPERTIES WORKING_DIRECTORY {_bracket(str(root))} '
                     f'TIMEOUT {t["timeout"]} SKIP_RETURN_CODE 77 '
                     f'LABELS {_bracket(t["group"] + ";" + t["module"])}{serial})\n')
    listing = build / 'tests.cmake'
    listing.write_text(''.join(lines), encoding='utf-8')
    run = subprocess.run(['cmake', '--fresh', '-S', str(Path(__file__).parent), '-B', str(build),
                          f'-DGODTEST_TESTS={listing}'], capture_output=True, text=True)
    if run.returncode:
        raise InfraError(f'cmake не настроил проект:\n{run.stdout}{run.stderr}')


def _parse(junit, tests, run_dir):
    cases = {}
    if junit.is_file():
        try:
            # управляющие символы из вывода тестов делают XML неразборчивым
            text = junit.read_bytes().decode('utf-8', 'replace')
            text = ''.join(c for c in text if c in '\t\n\r' or ord(c) >= 32)
            cases = {c.get('name'): c for c in ET.fromstring(text.encode()).iter('testcase')}
        except ET.ParseError as error:
            print(f'не удалось разобрать {junit}: {error}', file=sys.stderr)
    logs = run_dir / 'logs'
    logs.mkdir()
    results = []
    for t in tests:
        case = cases.get(t['name'])
        status, seconds, output = 'error', 0.0, 'нет результата CTest'
        if case is not None:
            seconds = float(case.get('time') or 0)
            output = case.findtext('system-out') or ''
            failure, skipped = case.find('failure'), case.find('skipped')
            if failure is not None:
                status = 'timeout' if 'timeout' in (failure.get('message') or '').lower() else 'failed'
            elif skipped is not None and 'SKIP_RETURN_CODE' in (skipped.get('message') or ''):
                status = 'skipped'
            elif case.get('status') == 'run':
                status = 'passed'
        log = logs / f'{t["name"]}.log'
        log.write_text(output, encoding='utf-8')
        last = next((line.strip() for line in reversed(output.splitlines()) if line.strip()), '')
        results.append({'name': t['name'], 'module': t['module'], 'group': t['group'], 'status': status,
                        'seconds': round(seconds, 2), 'log': str(log.relative_to(run_dir)), 'summary': last[:200]})
    return results


def run(root, all_tests, selected, jobs, argv):
    """Запускает выбранные тесты и возвращает запись прогона."""
    base = results_dir(root)
    with open(base / 'lock', 'w') as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except OSError:
            raise InfraError('другой ./test уже выполняется в этом репозитории') from None
        started = datetime.datetime.now()
        run_dir = base / 'runs' / started.strftime('%Y%m%d-%H%M%S-%f')
        run_dir.mkdir(parents=True)
        build = base / 'ctest'
        _register(root, build, all_tests)
        names = run_dir / 'selected.txt'
        names.write_text(''.join(t['name'] + '\n' for t in selected), encoding='utf-8')
        junit = run_dir / 'junit.xml'
        try:
            code = subprocess.run(['ctest', '--test-dir', str(build), '--tests-from-file', str(names),
                                   '--output-junit', str(junit), '--no-tests=error',
                                   '--test-output-size-passed', '1000000',
                                   '--test-output-size-failed', '4000000', '-j', str(jobs)]).returncode
        except OSError as error:
            raise InfraError(f'ctest не запустился: {error}') from None
        results = _parse(junit, selected, run_dir)
        ok = code == 0 and all(r['status'] in ('passed', 'skipped') for r in results)
        record = {'id': run_dir.name, 'started': started.isoformat(timespec='seconds'),
                  'sha': git(root, 'rev-parse', 'HEAD').strip(),
                  'dirty': bool(git(root, 'status', '--porcelain').strip()),
                  'platform': platform_name(), 'argv': argv, 'ctest_exit': code, 'ok': ok, 'tests': results}
        (run_dir / 'run.json').write_text(json.dumps(record, ensure_ascii=False, indent=1), encoding='utf-8')
        (base / 'latest').write_text(run_dir.name)
        for old in sorted((base / 'runs').iterdir())[:-KEEP_RUNS]:
            subprocess.run(['rm', '-rf', '--', str(old)])
    return record


def latest(root):
    base = root / RESULTS
    try:
        name = (base / 'latest').read_text().strip()
        return json.loads((base / 'runs' / name / 'run.json').read_text(encoding='utf-8')), base / 'runs' / name
    except (OSError, ValueError):
        raise ConfigError('нет сохранённого прогона: сначала запустите тесты') from None
