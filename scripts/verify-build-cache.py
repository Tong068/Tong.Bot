"""Verify Cargo cache hits and source invalidation in an isolated temporary crate."""
import argparse
import json
from pathlib import Path
import shutil
import subprocess
import tempfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--scratch-dir', type=Path, required=True)
    args = parser.parse_args()
    repository = Path(__file__).resolve().parent.parent
    args.scratch_dir.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='cargo-cache-check-', dir=args.scratch_dir) as directory:
        root = Path(directory)
        (root / 'src').mkdir()
        (root / '.cargo').mkdir()
        shutil.copyfile(repository / '.cargo/config.toml', root / '.cargo/config.toml')
        shutil.copyfile(repository / 'rust-toolchain.toml', root / 'rust-toolchain.toml')
        (root / 'Cargo.toml').write_text(
            '[package]\nname="tong-build-cache-fixture"\nversion="0.0.0"\n'
            'edition="2024"\n[workspace]\n[profile.release]\nlto="thin"\nstrip=true\n',
            encoding='utf-8',
        )
        source = root / 'src/main.rs'
        source.write_text('fn main() { println!("cache-v1"); }\n', encoding='utf-8')
        subprocess.run(['cargo', 'generate-lockfile', '--offline'], cwd=root, check=True, capture_output=True)
        try:
            def build(expected, fresh):
                result = subprocess.run(
                    ['cargo', 'build', '--locked', '--offline', '--release', '--message-format=json'],
                    cwd=root, check=True, text=True, capture_output=True,
                )
                artifacts = [row for line in result.stdout.splitlines()
                             if (row := json.loads(line)).get('reason') == 'compiler-artifact'
                             and row['target']['name'] == 'tong-build-cache-fixture']
                assert len(artifacts) == 1 and artifacts[0]['fresh'] is fresh, artifacts
                executable = artifacts[0]['executable']
                output = subprocess.check_output([executable], text=True).strip()
                assert output == expected, output
                return {'output': output, 'fresh': artifacts[0]['fresh']}

            first = build('cache-v1', False)
            cached = build('cache-v1', True)
            source.write_text('fn main() { println!("cache-v2"); }\n', encoding='utf-8')
            changed = build('cache-v2', False)
            recached = build('cache-v2', True)
            print(json.dumps({'first': first, 'cached': cached, 'changed': changed,
                              'recached': recached, 'production_sources_modified': False}))
        finally:
            # The workspace-path hash isolates this fixture from the real project's cache.
            subprocess.run(['cargo', 'clean'], cwd=root, check=True, capture_output=True)


if __name__ == '__main__':
    main()
