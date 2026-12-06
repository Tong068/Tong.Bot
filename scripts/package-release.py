"""Package native binaries and the production web UI without private runtime data."""
import argparse
import hashlib
from pathlib import Path
import shutil
import tarfile
import zipfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--platform', choices=('windows-x86_64', 'linux-x86_64'), required=True)
    parser.add_argument('--binary-dir', type=Path, required=True)
    parser.add_argument('--web-dir', type=Path, default=Path('web/dist'))
    parser.add_argument('--output-dir', type=Path, default=Path('artifacts/release'))
    args = parser.parse_args()
    repository = Path(__file__).resolve().parent.parent
    suffix = '.exe' if args.platform.startswith('windows-') else ''
    command = '.\\tong-server.exe' if suffix else './tong-server'
    binaries = [args.binary_dir / (name + suffix) for name in ('tong-server', 'tong-media-tool')]
    for required in (*binaries, args.web_dir / 'index.html'):
        if not required.is_file():
            parser.error(f'Build output not found: {required}')

    args.output_dir.mkdir(parents=True, exist_ok=True)
    name = f'tong-bot-{args.platform}'
    package = args.output_dir / name
    # A fresh staging directory avoids carrying files over from an older build.
    package.mkdir()
    for binary in binaries:
        destination = package / binary.name
        shutil.copy2(binary, destination)
        destination.chmod(0o755)
    shutil.copytree(args.web_dir, package / 'web' / 'dist')
    shutil.copytree(repository / 'docs', package / 'docs')
    shutil.copytree(repository / 'web' / 'licenses', package / 'web' / 'licenses')
    for document in ('README.md', 'THIRD_PARTY_NOTICES.md'):
        shutil.copy2(repository / document, package / document)
    (package / 'RUNNING.txt').write_text(
        'Tong.Bot\n\n'
        'Open a terminal in this directory and run:\n'
        f'  {command}\n\n'
        'Admin UI: http://127.0.0.1:8080/admin/\n'
        'Configure your external Tong.sign service in the admin UI.\n'
        'Keep web/dist alongside the executable; no Node.js or Rust is needed.\n'
        'Private data is stored under .private/tong-client in the working directory.\n'
        'For audio/video conversion, install ffmpeg and ffprobe on PATH.\n'
        'tong-media-tool is included beside the server.\n'
        'Linux requires glibc 2.36 or newer and a system CA certificate bundle.\n'
        'See docs/deployment.md for configuration and container deployment.\n',
        encoding='utf-8',
    )

    if suffix:
        archive = args.output_dir / f'{name}.zip'
        with zipfile.ZipFile(archive, 'w', zipfile.ZIP_DEFLATED) as output:
            for source in sorted(package.rglob('*')):
                if source.is_file():
                    output.write(source, source.relative_to(args.output_dir))
    else:
        archive = args.output_dir / f'{name}.tar.gz'
        with tarfile.open(archive, 'w:gz') as output:
            output.add(package, arcname=name)
    with archive.open('rb') as source:
        checksum = hashlib.file_digest(source, 'sha256').hexdigest()
    archive.with_name(archive.name + '.sha256').write_text(
        f'{checksum}  {archive.name}\n', encoding='utf-8', newline='\n',
    )
    print(f'Created {archive}')


if __name__ == '__main__':
    main()
