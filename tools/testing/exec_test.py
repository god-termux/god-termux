"""Запускает один тест из манифеста без shell. Вызывается только из CTest."""
import json
import os
import shutil
import sys

manifest, name = sys.argv[1], sys.argv[2]
with open(manifest, encoding='utf-8') as stream:
    test = json.load(stream)[name]
for need in test.get('requires', []):
    path = os.path.expandvars(need)
    if not (os.path.exists(path) if '/' in path else shutil.which(path)):
        print(f'SKIP: нет {need}')
        sys.exit(77)
sys.stdout.flush()
try:
    os.execvp(test['command'][0], test['command'])
except OSError as error:
    print(f'не удалось запустить {test["command"][0]}: {error}')
    sys.exit(127)
