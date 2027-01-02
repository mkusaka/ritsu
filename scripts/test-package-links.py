"""Exercise the release-link command without editing the checkout."""
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

with tempfile.TemporaryDirectory() as directory:
    root = Path(directory)
    script = root / 'scripts/package-links.py'
    script.parent.mkdir()
    shutil.copy(Path(__file__).with_name(script.name), script)
    readme = root / 'crates/ritsu/README.md'
    readme.parent.mkdir(parents=True)
    prefix = 'https://github.com/mkusaka/ritsu/'
    original = (f'[guide]({prefix}blob/main/docs/guide.md#first-hour)\n'
                f'[crate]({prefix}tree/v0.9.0/crates/ritsu)\n'
                '[other](https://github.com/example/other/blob/main/README.md)\n')
    readme.write_text(original)
    cmd = [sys.executable, script, 'v1.0.0-rc.1']
    assert subprocess.run([*cmd, '--check'], capture_output=True).returncode == 1
    assert readme.read_text() == original
    subprocess.run(cmd, check=True)
    assert readme.read_text() == original.replace('/blob/main/docs', '/blob/v1.0.0-rc.1/docs').replace('/tree/v0.9.0/', '/tree/v1.0.0-rc.1/')
    subprocess.run([*cmd, '--check'], check=True)
    assert subprocess.run([sys.executable, script, 'main'], capture_output=True).returncode == 2
