"""Выбор модулей по изменённым файлам."""
from registry import git

# Изменения этих путей влияют на сам запуск тестов: выполняется весь набор.
INFRA_DIRS = ('tools/testing/',)
INFRA_FILES = ('test',)


def _diff(root, *args):
    """(статус, путь) из git diff; переименование даёт оба пути."""
    fields = iter(git(root, 'diff', '--name-status', '-z', '-M', *args).split('\0'))
    for status in fields:
        if not status:
            continue
        if status[0] in 'RC':
            old, new = next(fields), next(fields)
            yield ('D' if status[0] == 'R' else 'M'), old
            yield 'A', new
        else:
            yield status[0], next(fields)


def changed_files(root, base=None):
    """Индекс, рабочее дерево, новые файлы и (с base) коммиты от общей базы."""
    found = []
    if base:
        if base.startswith('-'):
            from registry import ConfigError
            raise ConfigError(f'недопустимая ревизия: {base}')
        merge_base = git(root, 'merge-base', base, 'HEAD').strip()
        found += _diff(root, merge_base, 'HEAD')
    found += _diff(root, '--cached', 'HEAD')
    found += _diff(root)
    found += [('A', p) for p in git(root, 'ls-files', '-z', '--others', '--exclude-standard').split('\0') if p]
    files = {}
    for status, path in found:
        if files.get(path) != 'D':
            files[path] = status
    return files


def _inside(path, prefix):
    return path == prefix.rstrip('/') or path.startswith(prefix.rstrip('/') + '/')


def select(modules, files):
    """Возвращает ({модуль: причина}, причина полного запуска | None, непокрытые файлы)."""
    direct, uncovered = {}, []
    for path, status in sorted(files.items()):
        mapping = path == 'TEST_MAPPING' or path.endswith('/TEST_MAPPING')
        if path in INFRA_FILES or any(_inside(path, d) for d in INFRA_DIRS):
            return {m: f'общая инфраструктура: {path}' for m in modules}, path, []
        if mapping and status == 'D':
            return {m: f'удалён или перенесён {path}' for m in modules}, path, []
        owners = [name for name, m in modules.items()
                  if m['file'] == path or any(_inside(path, p) for p in m['paths'])]
        for name in owners:
            direct.setdefault(name, f'изменён {path}')
        if not owners:
            uncovered.append(path)
    selected = dict(direct)
    queue = list(direct)
    while queue:
        changed = queue.pop(0)
        for name, module in modules.items():
            if changed in module['depends_on'] and name not in selected:
                selected[name] = f'зависит от {changed}'
                queue.append(name)
    return selected, None, uncovered
