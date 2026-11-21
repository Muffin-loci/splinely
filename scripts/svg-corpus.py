#!/usr/bin/env python3
"""SVG import coverage on real installed SVG files (no copied artwork).

Two parts:
1. Fixed fixtures (Mint-X/Adwaita icons) with an expected outcome. Missing fixtures are
   listed as `missing` (the packages differ between distributions) unless --strict-fixtures.
2. Coverage sweep: every *.svg below the corpus directories (sorted, evenly sampled down to
   --limit), imported with `splinely-cli import-svg`. Counts imported / rejected files, the
   approximated/dropped diagnostic codes and the rejection codes. A rejected import must
   leave the destination file untouched; an imported one must export again.

With --baseline OTHER_CLI the same sweep runs with an older binary and the report shows
coverage before/after side by side.

Pixel fidelity (when ImageMagick with librsvg and Pillow are installed, --no-pixels skips it):
the original SVG and the static export of the imported project are both rendered by librsvg
(an independent renderer) at 128x128 over white; a file "matches" when the mean RGB difference
is below 1 %. Rejected imports count as mismatches.

Run: python3 scripts/svg-corpus.py [OUT] [CLI] [--baseline PATH] [--limit N] [--dir DIR ...]
     [--strict-fixtures]
"""
import argparse
import collections
import hashlib
import json
from pathlib import Path
import subprocess

ap = argparse.ArgumentParser()
ap.add_argument('out', nargs='?', default='/tmp/splinely-svg-corpus')
ap.add_argument('cli', nargs='?', default='target/debug/splinely-cli')
ap.add_argument('--baseline', default=None, help='older splinely-cli for a before/after comparison')
ap.add_argument('--limit', type=int, default=400)
ap.add_argument('--dir', action='append', default=None)
ap.add_argument('--strict-fixtures', action='store_true')
ap.add_argument('--no-pixels', action='store_true')
args = ap.parse_args()
out = Path(args.out)
cli = str(Path(args.cli).resolve())
out.mkdir(parents=True, exist_ok=True)

fixtures = [
 ('/usr/share/icons/Mint-X/status/scalable/network-cellular-signal-good-symbolic.svg', True, 'Mint-X GPL-3+, linuxmint/mint-x-icons'),
 ('/usr/share/icons/Mint-X/actions/scalable/window-minimize-symbolic.svg', True, 'Mint-X GPL-3+, linuxmint/mint-x-icons'),
 ('/usr/share/icons/Mint-X/actions/scalable/open-menu-symbolic.svg', True, 'Mint-X GPL-3+, linuxmint/mint-x-icons'),
 ('/usr/share/icons/Adwaita/symbolic/categories/applications-utilities-symbolic.svg', True, 'GNOME Project; LGPLv3 or CC-BY-SA-3.0-US'),
 ('/usr/share/icons/Adwaita/scalable/devices/audio-headphones.svg', True, 'GNOME Project; LGPLv3 or CC-BY-SA-3.0-US'),
 ('/usr/share/icons/Mint-X/actions/96/address-book-new.svg', True, 'Mint-X GPL-3+, linuxmint/mint-x-icons'),
 ('/usr/share/icons/Mint-Y/actions/symbolic/system-reboot-symbolic.svg', True, 'Mint-Y icon-files CC-BY-SA-4; linuxmint/mint-y-icons'),
 ('/usr/share/icons/Mint-X/apps/96/tomahawk.svg', True, 'Mint-X GPL-3+, linuxmint/mint-x-icons'),
]
corpus_dirs = args.dir or [
 '/usr/share/icons/Adwaita/scalable',
 '/usr/share/icons/Adwaita/symbolic',
 '/usr/share/icons/hicolor/scalable',
 '/usr/share/icons/hicolor/symbolic',
 '/usr/share/icons/Mint-X',
 '/usr/share/icons/Mint-Y',
 '/usr/share/help/C',
 '/usr/share/backgrounds',
 '/usr/share/libwacom/layouts',
 '/usr/share/pixmaps',
 '/usr/share/gnome-maps',
 '/usr/share/colord/icons',
 '/usr/share/anaconda/pixmaps',
]


def import_one(binary, source, dest):
 dest.write_text('unchanged sentinel')
 run = subprocess.run([binary, 'import-svg', str(source), '--output', str(dest)], text=True, capture_output=True)
 if run.returncode == 0:
  try:
   report = json.loads(run.stdout).get('report', {})
  except ValueError:
   report = {}
  return True, report, None
 assert dest.read_text() == 'unchanged sentinel', f'Rejected import overwrote destination: {source}'
 try:
  err = json.loads(run.stderr)['error']
 except (ValueError, KeyError):
  return False, {}, {'code': 'cli-error', 'message': run.stderr[-300:]}
 rep = err.get('importReport') or {}
 code = next((d['code'] for d in rep.get('diagnostics', []) if d['status'] == 'rejected'), err.get('code', '?'))
 return False, rep, {'code': code, 'message': err.get('message', '')}


import shutil
pixels = not args.no_pixels and shutil.which('magick') is not None
if pixels:
 try:
  from PIL import Image, ImageChops, ImageStat
 except ImportError:
  pixels = False


def raster(svg, png):
 run = subprocess.run(['magick', '-background', 'white', f'RSVG:{svg}', '-flatten', '-resize', '128x128!', str(png)], capture_output=True, timeout=60)
 return run.returncode == 0 and Path(png).exists()


def difference(a, b):
 with Image.open(a) as x, Image.open(b) as y:
  diff = ImageChops.difference(x.convert('RGB'), y.convert('RGB'))
  return sum(ImageStat.Stat(diff).mean) / (3 * 255)


def sweep(binary, files, tag, export):
 stats = {'files': len(files), 'imported': 0, 'rejected': 0, 'lossless': 0, 'pixelMatch': 0, 'pixelChecked': 0,
          'rejections': collections.Counter(), 'approximated': collections.Counter(),
          'dropped': collections.Counter(), 'failed': []}
 for i, f in enumerate(files):
  dest = out / f'{tag}-{i}.sply.json'
  ok, report, err = import_one(binary, f, dest)
  if ok:
   stats['imported'] += 1
   if not (report.get('approximated') or report.get('dropped')):
    stats['lossless'] += 1
   for d in report.get('diagnostics', []):
    if d['status'] in ('approximated', 'dropped'):
     stats[d['status']][d['code']] += d.get('count', 1)
   if export or pixels:
    exported = out / f'{tag}-{i}.svg'
    subprocess.run([binary, 'export', str(dest), '--output', str(exported)], check=True, capture_output=True)
    if pixels:
     ref, got = out / f'ref-{i}.png', out / f'{tag}-{i}.png'
     if ref.exists() or raster(f, ref):
      stats['pixelChecked'] += 1
      if raster(exported, got) and difference(ref, got) < 0.01:
       stats['pixelMatch'] += 1
      else:
       stats.setdefault('pixelMismatch', []).append(str(f))
  else:
   if pixels and ((out / f'ref-{i}.png').exists() or raster(f, out / f'ref-{i}.png')):
    stats['pixelChecked'] += 1
   stats['rejected'] += 1
   stats['rejections'][err['code']] += 1
   stats['failed'].append({'file': str(f), **err})
 return stats


# 1. Fixed fixtures.
results = []
for i, (source, expected, license_note) in enumerate(fixtures):
 p = Path(source)
 if not p.is_file():
  assert not args.strict_fixtures, f'Missing corpus fixture: {source}'
  results.append({'source': source, 'status': 'missing', 'license': license_note})
  continue
 data = p.read_bytes()
 project = out / f'fixture-{i}.json'
 ok, report, err = import_one(cli, p, project)
 assert ok == expected, (source, expected, err)
 record = {'source': source, 'sha256': hashlib.sha256(data).hexdigest(), 'bytes': len(data), 'license': license_note, 'imported': ok}
 if ok:
  document = json.loads(project.read_text())
  assert document['nodes']
  subprocess.run([cli, 'export', str(project), '--output', str(out / f'fixture-{i}.svg')], check=True, capture_output=True)
  record['nodes'] = len(document['nodes'])
  record['export'] = str(out / f'fixture-{i}.svg')
 else:
  record['error'] = err
 results.append(record)

# 2. Coverage sweep.
files = sorted({p.resolve() for d in corpus_dirs if Path(d).is_dir() for p in Path(d).rglob('*.svg') if p.is_file()})
if len(files) > args.limit:
 step = len(files) / args.limit
 files = [files[int(i * step)] for i in range(args.limit)]
after = sweep(cli, files, 'after', True)
before = sweep(str(Path(args.baseline).resolve()), files, 'before', False) if args.baseline else None


def pct(s):
 text = f"{s['imported']}/{s['files']} ({100 * s['imported'] / max(1, s['files']):.1f} %)"
 if s['pixelChecked']:
  text += f", pixel match {s['pixelMatch']}/{s['pixelChecked']} ({100 * s['pixelMatch'] / s['pixelChecked']:.1f} %)"
 return text


def top(counter, n=12):
 return ', '.join(f'{k} {v}' for k, v in counter.most_common(n)) or '-'


def plain(s):
 return {k: (dict(v) if isinstance(v, collections.Counter) else v) for k, v in s.items()}


manifest = {'fixtures': results, 'files': [str(f) for f in files], 'after': plain(after)}
if before:
 manifest['before'] = plain(before)
(out / 'manifest.json').write_text(json.dumps(manifest, indent=2))
present = [r for r in results if r.get('status') != 'missing']
print(f'fixtures: {len(present)} present ({sum(r.get("imported", False) for r in present)} imported), {len(results) - len(present)} missing')
if before:
 print(f'coverage before: {pct(before)} imported, {before["lossless"]} without losses; rejections: {top(before["rejections"])}')
print(f'coverage after:  {pct(after)} imported, {after["lossless"]} without losses; rejections: {top(after["rejections"])}')
print(f'  approximated: {top(after["approximated"])}')
print(f'  dropped:      {top(after["dropped"])}')
print(f'PASS: manifest {out / "manifest.json"}')
