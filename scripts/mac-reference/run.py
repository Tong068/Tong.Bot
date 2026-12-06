"""Read-only reference build in a new scratch directory; synthetic tests only."""
import argparse
import json
from pathlib import Path
import re
import shutil
import subprocess
import tempfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--reference', required=True, type=Path)
    parser.add_argument('--dotnet', default='dotnet')
    parser.add_argument('--output', required=True, type=Path)
    parser.add_argument('--response-output', type=Path)
    parser.add_argument('--adapter-tests', action='store_true')
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[2]
    private = root / '.private'
    private.mkdir(exist_ok=True)
    scratch = Path(tempfile.mkdtemp(prefix='mac-reference-', dir=private))
    projects = ['Lagrange.Core', 'Lagrange.Core.Generator', 'Lagrange.Proto', 'Lagrange.Proto.Generator']
    if args.adapter_tests:
        projects += ['Lagrange.Milky', 'Lagrange.Milky.Generator', 'tests/Tong.Adapter.Tests']
    for project in projects:
        source = args.reference / project
        if not source.is_dir():
            raise SystemExit(f'Missing reference project: {source}')
        for path in source.rglob('*'):
            rel = path.relative_to(args.reference)
            if not path.is_file() or {'obj', 'bin', '.private'}.intersection(rel.parts):
                continue
            if path.suffix not in {'.cs', '.csproj', '.props', '.targets', '.json'}:
                continue
            target = scratch / rel
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(path, target)
    # Use the installed .NET 10 SDK/runtime in the scratch copy only. Do not
    # override generator netstandard2.0 targets or alter any protocol source.
    for name in ['Lagrange.Core', 'Lagrange.Proto']:
        project = scratch / name / f'{name}.csproj'
        text = re.sub(r'<TargetFrameworks>.*?</TargetFrameworks>',
                      '<TargetFrameworks>net10.0</TargetFrameworks>', project.read_text(encoding='utf-8-sig'))
        project.write_text(text, encoding='utf-8')
    wire = scratch / 'Wire'
    wire.mkdir()
    for name in ['Program.cs', 'ResponseVectors.cs', 'Wire.csproj']:
        shutil.copyfile(Path(__file__).parent / name, wire / name)
    options = ['-c', 'Release', '-p:PublishAot=false', '-p:IsAotCompatible=false']
    if args.adapter_tests:
        subprocess.run([args.dotnet, 'run', '--project', str(scratch / 'tests/Tong.Adapter.Tests'), *options], check=True)
    output = args.output.resolve()
    output.parent.mkdir(parents=True, exist_ok=True)
    subprocess.run([args.dotnet, 'run', '--project', str(wire), *options, '--', str(output)], check=True)
    if args.response_output:
        rows = json.loads(output.read_text(encoding='utf-8'))
        args.response_output.parent.mkdir(parents=True, exist_ok=True)
        args.response_output.write_text(json.dumps({k: v for k, v in rows.items() if k.startswith('response_')}, indent=2) + '\n', encoding='utf-8')
    print(f'Synthetic reference vectors: {output}')


if __name__ == '__main__':
    main()
