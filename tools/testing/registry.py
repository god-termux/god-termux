"""Поиск и проверка файлов TEST_MAPPING."""
import json
import re
import subprocess

GROUPS = ('unit', 'integration', 'device', 'benchmark')
PLATFORMS = ('termux', 'linux', 'any')
RESERVED = ('all', 'changed', 'failed', 'list', 'report')
NAME = re.compile(r'[A-Za-z0-9][A-Za-z0-9_.-]*\Z')


class ConfigError(Exception):
    pass


def git(root, *args):
    run = subprocess.run(['git', '-C', str(root), *args], capture_output=True)
    if run.returncode:
        raise ConfigError(f'git {" ".join(args)}: {run.stderr.decode(errors="replace").strip()}')
    return run.stdout.decode('utf-8', 'surrogateescape')


def mapping_files(root):
    """Отслеживаемые и новые TEST_MAPPING; игнорируемые каталоги Git пропускает сам."""
    out = git(root, 'ls-files', '-z', '--cached', '--others', '--exclude-standard', '--',
              'TEST_MAPPING', '*/TEST_MAPPING')
    return sorted({p for p in out.split('\0') if p and (root / p).is_file()})


def _fields(where, data, required, optional=()):
    if not isinstance(data, dict):
        raise ConfigError(f'{where}: ожидается объект')
    missing = [k for k in required if k not in data]
    unknown = [k for k in data if k not in required and k not in optional]
    if missing or unknown:
        raise ConfigError(f'{where}: нет полей {missing}, лишние поля {unknown}')


def _strings(where, value, empty_ok):
    if (not isinstance(value, list) or not (value or empty_ok)
            or not all(isinstance(v, str) and v and '\0' not in v for v in value)):
        raise ConfigError(f'{where}: ожидается {"" if empty_ok else "непустой "}список строк')


def _name(where, value):
    if not isinstance(value, str) or not NAME.match(value) or value in RESERVED:
        raise ConfigError(f'{where}: недопустимое имя {value!r}')


def load(root):
    """Возвращает {имя модуля: модуль}; тесты внутри модуля, поле file хранит источник."""
    modules, names = {}, {}
    for path in mapping_files(root):
        try:
            data = json.loads((root / path).read_text(encoding='utf-8'))
        except (ValueError, OSError) as error:
            raise ConfigError(f'{path}: {error}') from None
        _fields(path, data, ('module', 'paths', 'depends_on', 'tests'))
        _name(f'{path}: module', data['module'])
        _strings(f'{path}: paths', data['paths'], False)
        _strings(f'{path}: depends_on', data['depends_on'], True)
        for p in data['paths']:
            if p.startswith('/') or '..' in p.split('/'):
                raise ConfigError(f'{path}: путь должен быть относительным от корня без "..": {p}')
        if data['module'] in modules:
            raise ConfigError(f'модуль {data["module"]} объявлен дважды: {modules[data["module"]]["file"]} и {path}')
        if not isinstance(data['tests'], list):
            raise ConfigError(f'{path}: tests должен быть списком')
        for test in data['tests']:
            _fields(f'{path}: тест', test, ('name', 'group', 'platform', 'command', 'timeout'), ('requires', 'serial'))
            _name(f'{path}: name', test['name'])
            where = f'{path}: {test["name"]}'
            if test['name'] in names:
                raise ConfigError(f'тест {test["name"]} объявлен дважды: {names[test["name"]]} и {path}')
            names[test['name']] = path
            if test['group'] not in GROUPS:
                raise ConfigError(f'{where}: group должен быть из {GROUPS}')
            if test['platform'] not in PLATFORMS:
                raise ConfigError(f'{where}: platform должен быть из {PLATFORMS}')
            _strings(f'{where}: command', test['command'], False)
            _strings(f'{where}: requires', test.get('requires', []), True)
            timeout = test['timeout']
            if isinstance(timeout, bool) or not isinstance(timeout, (int, float)) or timeout <= 0:
                raise ConfigError(f'{where}: timeout должен быть положительным числом секунд')
            if not isinstance(test.get('serial', False), bool):
                raise ConfigError(f'{where}: serial должен быть true или false')
        data['file'] = path
        modules[data['module']] = data

    state = {}

    def visit(name, chain):
        if state.get(name) == 'done':
            return
        if state.get(name) == 'open':
            raise ConfigError('цикл зависимостей: ' + ' -> '.join(chain + [name]))
        state[name] = 'open'
        for dep in modules[name]['depends_on']:
            if dep not in modules:
                raise ConfigError(f'{modules[name]["file"]}: неизвестный модуль в depends_on: {dep}')
            visit(dep, chain + [name])
        state[name] = 'done'

    for name in modules:
        visit(name, [])
    return modules
