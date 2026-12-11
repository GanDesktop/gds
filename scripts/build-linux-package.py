#!/usr/bin/env python3
"""Build Arch packages or Debian/Ubuntu DEBs in a native cached container."""

import argparse
from contextlib import ExitStack
import hashlib
from datetime import datetime, timezone
from email.utils import format_datetime
import os
import re
from pathlib import Path
import runpy
import shutil
import subprocess
import tempfile
import tomllib

DEB_RELEASES = {
    ('debian', 'bookworm'): '12',
    ('debian', 'trixie'): '13',
    ('debian', 'forky'): '14',
    ('ubuntu', 'jammy'): '22.04',
    ('ubuntu', 'noble'): '24.04',
    ('ubuntu', 'oracular'): '24.10',
    ('ubuntu', 'plucky'): '25.04',
    ('ubuntu', 'questing'): '25.10',
    ('ubuntu', 'resolute'): '26.04',
}


def resolve_deb_version_suffix(target: str, release: str) -> str | None:
    if (target, release) in DEB_RELEASES:
        return DEB_RELEASES[(target, release)]
    if re.fullmatch(r'\d+(?:\.\d+)?', release):
        return release
    return None


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('target', choices=['arch', 'debian', 'ubuntu'])
    parser.add_argument('--release', help='Debian/Ubuntu container release (default: trixie/noble)')
    parser.add_argument('--component', choices=['suite', 'mail'], default='suite')
    project = Path(__file__).resolve().parent.parent
    installer = runpy.run_path(str(project / 'packaging/linux/install.py'))
    installer['add_mail_registration_options'](parser)
    parser.add_argument('--cache-dir', type=Path, help='Parent directory for per-target container build caches')
    parser.add_argument('--offline-cargo-cache', type=Path, metavar='CARGO_HOME',
                        help='Use an existing Cargo registry and Git checkout cache read-only for an offline build')
    parser.add_argument('--profile', choices=['dev', 'release'])
    parser.add_argument('--package-release', type=int, help='Package revision for releases (default: timestamp)')
    source_group = parser.add_mutually_exclusive_group()
    source_group.add_argument('--release-tag', help='Arch: build the published tag from its downloaded source archive')
    source_group.add_argument('--source-archive', type=Path,
                              help='Arch: verify and build a local candidate archive with a gds-<version>/ root')
    parser.add_argument('--engine', choices=['docker', 'podman'],
                        default='docker' if shutil.which('docker') else 'podman')
    args = parser.parse_args()
    if args.offline_cargo_cache:
        args.offline_cargo_cache = args.offline_cargo_cache.resolve()
        if not all((args.offline_cargo_cache / child).is_dir() for child in ("registry", "git")):
            parser.error("--offline-cargo-cache requires registry and git directories")
    mail = args.component == 'mail'
    if mail and args.target == 'arch':
        parser.error('The Mail package uses the Debian or Ubuntu packaging recipe')
    registrations = installer['mail_registrations'](parser, args)
    args.profile = args.profile or ('release' if mail else 'dev')
    if args.package_release is not None and args.package_release < 1:
        parser.error('--package-release must be positive')
    if not shutil.which(args.engine):
        parser.error(f'{args.engine} is required')
    if args.target == 'arch' and args.release:
        parser.error('Arch is rolling; omit --release')
    if args.release_tag and (args.target != 'arch' or args.profile != 'release'):
        parser.error('--release-tag requires arch --profile release')
    if args.source_archive and (args.target != 'arch' or not args.source_archive.is_file()):
        parser.error('--source-archive requires arch and a readable local archive')
    release = args.release or {'arch': 'latest', 'debian': 'trixie', 'ubuntu': 'noble'}[args.target]
    if not release.replace('.', '').replace('-', '').isalnum():
        parser.error('release must be a container tag such as trixie or noble')
    packaging = 'arch' if args.target == 'arch' else 'debian'
    label = f'{args.target}-{release}' + ('-mail' if mail else '')
    cache_root = args.cache_dir.resolve() if args.cache_dir else project / 'target'
    cache = cache_root / label
    output = project / 'target' / ('arch' if packaging == 'arch' else 'deb') / label
    from_archive = args.release_tag or args.source_archive
    work = cache / ('archive' if from_archive else 'package')
    work.mkdir(parents=True, exist_ok=True)
    output.mkdir(parents=True, exist_ok=True)
    now = datetime.now(timezone.utc)
    stamp = now.strftime('%Y%m%d%H%M%S')
    version = tomllib.loads((project / 'Cargo.toml').read_text())['package']['version']
    revision = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=project, text=True).strip()
    if args.release_tag:
        if args.release_tag != f'v{version}':
            parser.error('--release-tag must be v<Cargo.toml version>')
        tag_revision = subprocess.check_output(
            ['git', 'rev-parse', '--verify', f'refs/tags/{args.release_tag}^{{commit}}'],
            cwd=project, text=True).strip()
        if tag_revision != revision:
            parser.error('HEAD must match --release-tag')
    image = f'gds-{packaging}-builder:{args.target}-{release}'
    build = [args.engine, 'build', '-t', image, '-f',
             str(project / 'packaging' / packaging / 'Containerfile')]
    if packaging == 'debian':
        build += ['--build-arg', f'BASE_IMAGE={args.target}:{release}']
    build += ['--build-arg', f'BUILD_UID={os.getuid()}', str(project / 'packaging' / packaging)]
    subprocess.run(build, check=True)

    if packaging == 'arch':
        for stale in output.glob('*.pkg.tar.zst'):
            stale.unlink()
        recipe = (project / 'packaging/arch/PKGBUILD.in').read_text()
        package_release = args.package_release or (1 if from_archive else stamp)
        recipe = recipe.replace('@VERSION@', version).replace('@REVISION@', str(package_release))
        if from_archive:
            archive = work / f'gds-{version}.tar.gz'
            if args.source_archive:
                shutil.copyfile(args.source_archive, archive)
                recipe = re.sub(r'^source=.*$', 'source=("gds-${pkgver}.tar.gz")', recipe, flags=re.M)
            else:
                subprocess.run(['curl', '--fail', '--location', '--retry', '3',
                                f'https://github.com/GanDesktop/gds/archive/refs/tags/{args.release_tag}.tar.gz',
                                '--output', str(archive)], check=True)
            with archive.open('rb') as source:
                checksum = hashlib.file_digest(source, 'sha256').hexdigest()
            recipe = recipe.replace('@SHA256@', checksum)
        else:
            # The source is bind-mounted in working-tree mode; this recipe stays in the cache.
            recipe = re.sub(r'^source=.*$', 'source=()', recipe, flags=re.M)
            recipe = re.sub(r'^sha256sums=.*$', 'sha256sums=()', recipe, flags=re.M)
        (work / 'PKGBUILD').write_text(recipe)
        if from_archive:
            recipe_dir = 'aur' if args.release_tag else 'candidate'
            entry = ['bash', '-ec', 'makepkg --cleanbuild --force; '
                     'namcap /output/*.pkg.tar.zst; '
                     f'mkdir -p /output/{recipe_dir}; cp PKGBUILD /output/{recipe_dir}/; '
                     f'makepkg --printsrcinfo > /output/{recipe_dir}/.SRCINFO']
        else:
            (work / 'src').mkdir(exist_ok=True)
            source = work / f'src/gds-{version}'
            if source.exists() and not source.is_symlink():
                shutil.rmtree(source)
            if not source.is_symlink():
                source.symlink_to('/source', target_is_directory=True)
            entry = ['bash', '-ec', 'makepkg --noextract --nodeps --force']
    else:
        for directory in (() if mail else (output, cache)):
            for pattern in ('*.deb', '*.buildinfo', '*.changes'):
                for stale in directory.glob(pattern):
                    stale.unlink()
        recipe = project / 'packaging/debian'
        if mail:
            recipe = recipe / 'mail'
        shutil.copytree(recipe, work / 'debian', dirs_exist_ok=True,
                        ignore=shutil.ignore_patterns('Containerfile', 'mail'))
        if args.package_release is not None:
            distro_version = resolve_deb_version_suffix(args.target, release)
            if distro_version is None:
                parser.error(f'Unknown numeric version for {args.target}:{release}')
            package_release = f'{args.package_release}~{args.target}{distro_version}'
        else:
            package_release = f'0.{stamp}'
        (work / 'debian/changelog').write_text(
            f'{"gds-mail" if mail else "gds"} ({version}-{package_release}) unstable; urgency=medium\n\n'
            f'  * Local {args.target} {release} build of {revision}.\n\n'
            f' -- 4t145 <u4t145@163.com>  {format_datetime(now)}\n')
        if mail:
            entry = ['bash', '-ec', """
                dpkg-buildpackage -b -us -uc -d
                arch=$(dpkg-architecture -qDEB_HOST_ARCH)
                version=$(dpkg-parsechangelog -S Version)
                name="gds-mail_${version}_${arch}"
                cp "/cache/$name.deb" "/cache/$name.buildinfo" "/cache/$name.changes" /output/
                debug="/cache/gds-mail-dbgsym_${version}_${arch}.deb"
                if test -f "$debug"; then cp "$debug" /output/; fi
            """]
        else:
            entry = ['bash', '-c', 'dpkg-buildpackage -b -us -uc -d && cp /cache/*.deb /cache/*.buildinfo /cache/*.changes /output/']

    command = [args.engine, 'run', '--rm', '--user', f'{os.getuid()}:{os.getgid()}']
    if args.engine == 'podman':
        command.append('--userns=keep-id')
    for source, destination, readonly in [(project, '/source', True), (cache, '/cache', False),
                                           (output, '/output', False)]:
        mount = f'type=bind,source={source},target={destination}' + (',readonly' if readonly else '')
        command += ['--mount', mount]
    environment = {
        'HOME': '/tmp', 'CARGO_HOME': '/cache/cargo', 'CARGO_TARGET_DIR': '/cache/target',
        'GDS_SOURCE': '/source', 'GDS_PROFILE': args.profile,
        'GDS_BUILD_TAG': os.environ.get('GDS_BUILD_TAG', 'unknown') if args.source_archive else revision,
        'PKGDEST': '/output', 'CARGO_NET_GIT_FETCH_WITH_CLI': 'true',
        'GIT_CONFIG_COUNT': '1', 'GIT_CONFIG_KEY_0': 'safe.directory', 'GIT_CONFIG_VALUE_0': '/source',
    }
    if args.offline_cargo_cache:
        for child in ('registry', 'git'):
            source = args.offline_cargo_cache / child
            command += ['--mount', f'type=bind,source={source},target=/cache/cargo/{child},readonly']
        environment['CARGO_NET_OFFLINE'] = 'true'
    for name in ['CARGO_BUILD_JOBS']:
        if name in os.environ:
            environment[name] = os.environ[name]
    for name, value in environment.items():
        command += ['--env', f'{name}={value}']
    if packaging == 'arch':
        command += ['--workdir', f'/cache/{work.name}']
    with ExitStack() as resources:
        for provider, registration in registrations.items():
            source = resources.enter_context(tempfile.NamedTemporaryFile(prefix=f'gds-mail-{provider}-', suffix='.json'))
            source.write(registration)
            source.flush()
            destination = f'/run/gds-mail-{provider}-oauth.json'
            command += ['--mount', f'type=bind,source={source.name},target={destination},readonly',
                        '--env', f'GDS_MAIL_{provider.upper()}_OAUTH_CLIENT={destination}']
        subprocess.run([*command, image, *entry], check=True)
    print(f'Packages: {output}')


if __name__ == '__main__':
    main()
