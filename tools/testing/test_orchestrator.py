"""Проверки самого ./test на временных Git-репозиториях: python3 tools/testing/test_orchestrator.py"""
import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SOURCE = Path(__file__).resolve().parents[2]
CHECK = 'import sys\nfrom pathlib import Path\nsys.exit(1 if Path(sys.argv[1]).exists() else 0)\n'


def test_entry(name, *command, group='unit', platform='any', timeout=60, **extra):
    return dict(name=name, group=group, platform=platform, command=list(command), timeout=timeout, **extra)


class Repo(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix='godtest-')
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name) / 'repo with space'
        self.root.mkdir()
        shutil.copy(SOURCE / 'test', self.root / 'test')
        shutil.copytree(SOURCE / 'tools/testing', self.root / 'tools/testing',
                        ignore=shutil.ignore_patterns('TEST_MAPPING', '__pycache__'))
        self.write('check.py', CHECK)
        self.mapping('a', [test_entry('a.check', sys.executable, 'check.py', 'break-a')])
        self.mapping('b', [test_entry('b.check', sys.executable, 'check.py', 'break-b')], ['a'])
        self.mapping('c', [test_entry('c.check', sys.executable, 'check.py', 'break-c'),
                           test_entry('c.device', 'false', group='device')])
        self.write('a/old name.txt', 'one\n' * 20)
        self.write('a/gone.txt', 'two\n' * 30)
        self.write('README', 'r\n')
        self.git('init', '-q', '-b', 'main')
        self.git('config', 'user.email', 'test@example.invalid')
        self.git('config', 'user.name', 'test')
        self.git('config', 'commit.gpgsign', 'false')
        self.commit('start')

    def write(self, path, text):
        target = self.root / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(text, encoding='utf-8')

    def mapping(self, module, tests, depends=(), paths=None):
        self.write(f'{module}/TEST_MAPPING', json.dumps(
            {'module': module, 'paths': paths or [f'{module}/'], 'depends_on': list(depends), 'tests': tests}))

    def git(self, *args):
        subprocess.run(['git', '-C', str(self.root), *args], check=True, capture_output=True)

    def commit(self, message):
        self.git('add', '-A')
        self.git('commit', '-qm', message)

    def run_test(self, *args, code=0, cwd=None):
        run = subprocess.run([sys.executable, str(self.root / 'test'), *args], cwd=cwd or self.root,
                             capture_output=True, text=True, timeout=300)
        output = run.stdout + run.stderr
        self.assertEqual(run.returncode, code, output)
        return output

    def chosen(self, *args):
        output = self.run_test(*args, '--dry-run')
        return sorted(line.split()[1].rstrip(':') for line in output.splitlines() if line.startswith('выбран'))

    def record(self):
        latest = self.root / '.test-results/latest'
        path = self.root / '.test-results/runs' / latest.read_text() / 'run.json'
        return json.loads(path.read_text(encoding='utf-8'))

    def statuses(self):
        return {t['name']: t['status'] for t in self.record()['tests']}

    def test_list_from_other_directory_and_new_untracked_module(self):
        self.mapping('new', [test_entry('new.check', 'true')])
        output = self.run_test('list', cwd=self.root.parent)
        self.assertIn('new.check', output)
        self.assertIn('b (зависит от a)', output)
        self.write('.gitignore', 'build/\n')
        self.mapping('build/copy', [test_entry('a.check', 'true')])
        self.run_test('list')  # копия в игнорируемом каталоге не даёт дубликата имени

    def test_changed_selects_dependents_and_explains(self):
        self.assertEqual(self.chosen('changed'), [])
        self.write('a/file', 'x')  # новый файл
        output = self.run_test('changed', '--dry-run')
        self.assertIn('выбран   a.check: изменён a/file', output)
        self.assertIn('выбран   b.check: зависит от a', output)
        self.assertNotIn('c.check', output)

    def test_changed_index_worktree_delete_and_rename(self):
        self.write('c/staged', 'x')
        self.git('add', 'c/staged')
        self.assertEqual(self.chosen('changed'), ['c.check'])
        (self.root / 'c/staged').unlink()  # осталось только в индексе
        self.assertEqual(self.chosen('changed'), ['c.check'])
        self.git('reset', '-q')
        (self.root / 'a/gone.txt').unlink()
        self.assertEqual(self.chosen('changed'), ['a.check', 'b.check'])
        self.git('checkout', '-q', '--', 'a/gone.txt')
        self.git('mv', 'a/old name.txt', 'c/new name.txt')  # старый и новый путь
        self.assertEqual(self.chosen('changed'), ['a.check', 'b.check', 'c.check'])

    def test_changed_with_base(self):
        self.git('checkout', '-qb', 'feature')
        self.write('c/committed', 'x')
        self.commit('feature')
        self.assertEqual(self.chosen('changed'), [])
        self.assertEqual(self.chosen('changed', '--base', 'main'), ['c.check'])
        self.run_test('changed', '--base', 'no-such-ref', code=2)

    def test_infrastructure_change_runs_everything(self):
        self.write('tools/testing/note', 'x')
        self.assertEqual(self.chosen('changed'), ['a.check', 'b.check', 'c.check'])

    def test_removed_mapping_runs_everything(self):
        (self.root / 'b/TEST_MAPPING').unlink()
        self.assertEqual(self.chosen('changed'), ['a.check', 'c.check'])

    def test_empty_selection_runs_nothing(self):
        self.write('README', 'changed\n')
        output = self.run_test('changed')
        self.assertIn('нечего запускать', output)
        self.assertIn('README', output)
        self.assertFalse((self.root / '.test-results/latest').exists())
        self.run_test('failed', code=2)

    def test_configuration_errors(self):
        good = (self.root / 'a/TEST_MAPPING').read_text()
        bad = {
            'не JSON': '{',
            'дубликат теста': good.replace('a.check', 'b.check'),
            'дубликат модуля': good.replace('"module": "a"', '"module": "c"'),
            'неизвестная зависимость': good.replace('"depends_on": []', '"depends_on": ["zzz"]'),
            'цикл': good.replace('"depends_on": []', '"depends_on": ["b"]'),
            'группа': good.replace('"unit"', '"fast"'),
            'команда строкой': good.replace('"command": [', '"command": "x", "unused": ['),
            'тайм-аут': good.replace('"timeout": 60', '"timeout": 0'),
            'путь наружу': good.replace('"a/"', '"../a/"'),
        }
        for reason, text in bad.items():
            with self.subTest(reason):
                self.write('a/TEST_MAPPING', text)
                self.assertIn('ошибка', self.run_test('list', code=2))
        self.write('a/TEST_MAPPING', good)
        self.assertIn('неизвестный модуль', self.run_test('nothing', code=2))

    def test_failure_report_and_retry(self):
        self.write('break-c', '')
        self.run_test('all', code=1)
        self.assertEqual(self.statuses(), {'a.check': 'passed', 'b.check': 'passed', 'c.check': 'failed'})
        record = self.record()
        self.assertTrue(record['dirty'])
        self.assertEqual(len(record['sha']), 40)
        run_dir = self.root / '.test-results/runs' / record['id']
        self.assertTrue((run_dir / 'junit.xml').is_file())
        self.assertIn('FAIL c.check', self.run_test('report', code=1))
        self.run_test('failed', code=1)
        self.assertEqual(list(self.statuses()), ['c.check'])
        (self.root / 'break-c').unlink()
        self.run_test('failed')
        self.assertEqual(self.statuses(), {'c.check': 'passed'})
        self.assertIn('нечего запускать', self.run_test('failed'))

    def test_timeout_skip_missing_program_and_literal_arguments(self):
        args = ['with space', '$HOME', 'semi;colon', '"quoted"', '$<CONFIG>', 'back\\slash', ']=]']
        show = 'import json, sys; print(json.dumps(sys.argv[1:]))'
        self.mapping('a', [
            test_entry('a.slow', sys.executable, '-c', 'import time; time.sleep(30)', timeout=2),
            test_entry('a.skip', 'true', requires=['no-such-program']),
            test_entry('a.missing', 'no-such-program'),
            test_entry('a.args', sys.executable, '-c', show, *args),
        ])
        self.run_test('a', '-j', '2', code=1)
        self.assertEqual(self.statuses(), {'a.slow': 'timeout', 'a.skip': 'skipped',
                                           'a.missing': 'failed', 'a.args': 'passed'})
        log = self.root / '.test-results/runs' / self.record()['id'] / 'logs/a.args.log'
        self.assertIn(json.dumps(args), log.read_text(encoding='utf-8'))

    def test_groups_platform_and_registry_update(self):
        output = self.run_test('c')
        self.assertIn('пропущен c.device', output)
        self.run_test('c', '--group', 'device', code=1)
        other = 'linux' if 'com.termux' in os.environ.get('PREFIX', '') else 'termux'
        self.mapping('c', [test_entry('c.added', 'true'), test_entry('c.other', 'false', platform=other)])
        output = self.run_test('c')
        self.assertIn(f'пропущен c.other: только {other}', output)
        self.assertEqual(self.statuses(), {'c.added': 'passed'})


if __name__ == '__main__':
    sys.dont_write_bytecode = True
    unittest.main(verbosity=2)
