"""Validate the prepared guest's configuration boundary without mounting anything."""
import json
from pathlib import Path
import runpy

decode = runpy.run_path(str(Path(__file__).resolve().parent.parent / 'guest/sandbox/prepared_start.py'))['decode']
recipe = 'a' * 64
valid = dict(schema=1, recipe=recipe, read_only=False, baseline=None)
for readonly in (False, True):
    for baseline in (None, 'b' * 64):
        config = dict(valid, read_only=readonly, baseline=baseline)
        assert decode(json.dumps(config).encode(), recipe) == config
invalid = [b'[]', b'null', b'{}', b'{', b' ' * 4097,
           json.dumps(valid).replace('"schema": 1', '"schema": 1, "schema": 1').encode()]
for field, value in [('schema', True), ('schema', 1.0), ('schema', 2), ('recipe', 'b' * 64),
                     ('recipe', None), ('read_only', 'false'), ('read_only', 0),
                     ('baseline', '../project'), ('baseline', 'B' * 64), ('baseline', {}),
                     ('unknown', 'ignored?')]:
    invalid.append(json.dumps(dict(valid, **{field:value})).encode())
for data in invalid:
    try:
        decode(data, recipe)
    except (ValueError, TypeError):
        continue
    raise AssertionError(f'Accepted invalid configuration: {data!r}')
print(f'PASS: four valid configurations and {len(invalid)} invalid/duplicate/oversized configurations')
