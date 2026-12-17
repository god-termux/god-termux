"""Команды ./test."""
import argparse
import os

import changes
import registry
import runner

DEFAULT_GROUPS = ('unit', 'integration')
MARKS = {'passed': 'ok  ', 'skipped': 'skip', 'failed': 'FAIL', 'timeout': 'TIME', 'error': 'ERR '}

HELP = '''\
цели:
  list              все модули и тесты
  all               весь набор
  <модуль>          тесты одного модуля
  changed           модули с изменёнными файлами и все, кто от них зависит
  failed            только упавшее в предыдущем прогоне
  report            итог предыдущего прогона без запуска

По умолчанию выполняются группы unit и integration для текущей платформы.
Коды выхода: 0 успех или нечего запускать, 1 есть упавшие тесты,
2 ошибка аргументов или TEST_MAPPING, 3 не сработали CMake/CTest.
'''


def parse(argv):
    parser = argparse.ArgumentParser(prog='./test', description='Единый запуск тестов god-termux.',
                                     epilog=HELP, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('target', help='list, all, changed, failed, report или имя модуля')
    parser.add_argument('--base', metavar='REF', help='для changed: учесть и коммиты от общей базы с REF')
    parser.add_argument('--group', action='append', metavar='G',
                        help=f'группы вместо unit,integration: {",".join(registry.GROUPS)}; можно повторять')
    parser.add_argument('-j', '--jobs', type=int, default=1, help='сколько тестов одновременно (по умолчанию 1)')
    parser.add_argument('--dry-run', action='store_true', help='показать выбор, ничего не запускать')
    args = parser.parse_args(argv)
    if args.jobs < 1:
        parser.error('-j должно быть не меньше 1')
    if args.base and args.target != 'changed':
        parser.error('--base работает только с changed')
    groups = [g for value in args.group or [] for g in value.split(',') if g]
    bad = [g for g in groups if g not in registry.GROUPS]
    if bad:
        parser.error(f'неизвестная группа: {", ".join(bad)}')
    args.groups = tuple(groups) or (registry.GROUPS if args.target == 'failed' else DEFAULT_GROUPS)
    return args


def show_report(root):
    record, run_dir = runner.latest(root)
    dirty = ' + локальные изменения' if record['dirty'] else ''
    print(f'прогон {record["started"]}, {record["sha"][:10]}{dirty}, {record["platform"]}')
    print(f'команда: ./test {" ".join(record["argv"])}')
    for t in record['tests']:
        print(f'  {MARKS[t["status"]]} {t["name"]:28} {t["seconds"]:8.1f} с  {t["summary"][:90]}')
    count = {s: sum(t['status'] == s for t in record['tests']) for s in MARKS}
    print('итог: ' + ', '.join(f'{s} {n}' for s, n in count.items() if n)
          + ' (один тест CTest может объединять много проверок)')
    print(f'логи и junit.xml: {run_dir}')
    return 0 if record['ok'] else 1


def show_failures(root):
    record, run_dir = runner.latest(root)
    for t in record['tests']:
        if t['status'] not in ('passed', 'skipped'):
            lines = (run_dir / t['log']).read_text(encoding='utf-8').splitlines()
            print(f'\n--- {t["name"]} ({t["status"]}), конец лога:')
            print('\n'.join(lines[-30:]))


def execute(root, argv):
    args = parse(argv)
    if args.target == 'report':
        return show_report(root)
    modules = registry.load(root)
    tests = [dict(t, module=name) for name, m in modules.items() for t in m['tests']]
    platform = runner.platform_name()

    if args.target == 'list':
        for name, module in modules.items():
            deps = f' (зависит от {", ".join(module["depends_on"])})' if module['depends_on'] else ''
            print(f'{name}{deps}  [{module["file"]}]')
            for t in module['tests']:
                if not args.group or t['group'] in args.groups:
                    print(f'  {t["name"]:28} {t["group"]:12} {t["platform"]}')
        return 0

    notes = []
    if args.target == 'all':
        wanted = {t['name']: 'весь набор' for t in tests}
    elif args.target == 'changed':
        files = changes.changed_files(root, args.base)
        chosen, full, uncovered = changes.select(modules, files)
        wanted = {t['name']: chosen[t['module']] for t in tests if t['module'] in chosen}
        if not files:
            notes.append('изменённых файлов нет')
        if uncovered:
            shown = ', '.join(uncovered[:10]) + (f' и ещё {len(uncovered) - 10}' if len(uncovered) > 10 else '')
            notes.append(f'файлы без тестов ({len(uncovered)}): {shown}')
    elif args.target == 'failed':
        record, _ = runner.latest(root)
        bad = {t['name']: f'прошлый прогон: {t["status"]}' for t in record['tests']
               if t['status'] not in ('passed', 'skipped')}
        gone = sorted(set(bad) - {t['name'] for t in tests})
        if gone:
            raise registry.ConfigError(f'упавших тестов больше нет в TEST_MAPPING: {", ".join(gone)}')
        wanted = bad
    elif args.target in modules:
        wanted = {t['name']: f'модуль {args.target}' for t in modules[args.target]['tests']}
    else:
        raise registry.ConfigError(f'неизвестный модуль: {args.target}. Есть: {", ".join(modules) or "ни одного"}')

    selected, skipped = [], []
    for t in tests:
        if t['name'] not in wanted:
            continue
        if t['platform'] not in (platform, 'any'):
            skipped.append(f'{t["name"]}: только {t["platform"]}, сейчас {platform}')
        elif t['group'] not in args.groups:
            skipped.append(f'{t["name"]}: группа {t["group"]} не выбрана (--group {t["group"]})')
        else:
            selected.append(t)

    for note in notes:
        print(note)
    for t in selected:
        print(f'выбран   {t["name"]}: {wanted[t["name"]]}')
    for line in skipped:
        print(f'пропущен {line}')
    if not selected:
        print('нечего запускать')
        return 0
    if args.dry_run:
        return 0
    print(flush=True)
    record = runner.run(root, tests, selected, args.jobs, argv)
    show_failures(root)
    print()
    show_report(root)
    return 0 if record['ok'] else 1


def main(root, argv):
    os.environ['PYTHONDONTWRITEBYTECODE'] = '1'
    try:
        return execute(root, argv)
    except registry.ConfigError as error:
        print(f'ошибка: {error}')
        return 2
    except runner.InfraError as error:
        print(f'ошибка запуска: {error}')
        return 3
    except KeyboardInterrupt:
        print('прервано')
        return 130
