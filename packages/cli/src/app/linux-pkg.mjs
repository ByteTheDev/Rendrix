// Linux distribution generators (Phase 13): Debian control metadata, Flatpak manifest JSON,
// and AppImage AppRun/AppDir metadata.

import { bundleId, desktopFile } from './packaging.mjs';

export function debianControl(project, version, arch = 'amd64') {
  const pkgName = String(project.name).toLowerCase().replace(/[^a-z0-9+.-]/g, '-');
  const lines = [
    `Package: ${pkgName}`,
    `Version: ${version}`,
    'Section: utils',
    'Priority: optional',
    `Architecture: ${arch}`,
    `Maintainer: ${project.author || 'Rendrix Developer <dev@rendrix.dev>'}`,
    `Description: ${project.title || project.name}`,
    ' Packaged with Rendrix native runtime (no Chromium or Electron).',
    '',
  ];
  return lines.join('\n');
}

export function flatpakManifest(project, version) {
  const id = bundleId(project);
  const finishArgs = [
    '--socket=wayland',
    '--socket=fallback-x11',
    '--share=ipc',
    '--device=dri',
  ];
  if (project.permissions?.network) finishArgs.push('--share=network');
  if (project.permissions?.notifications) finishArgs.push('--talk-name=org.freedesktop.Notifications');
  if (project.permissions?.tray) finishArgs.push('--talk-name=org.kde.StatusNotifierWatcher');
  return {
    'app-id': id,
    runtime: 'org.freedesktop.Platform',
    'runtime-version': '24.08',
    sdk: 'org.freedesktop.Sdk',
    command: project.name,
    'finish-args': finishArgs,
    modules: [
      {
        name: project.name,
        buildsystem: 'simple',
        'build-commands': [
          `install -Dm755 ${project.name} /app/bin/${project.name}`,
          `install -Dm644 ${id}.desktop /app/share/applications/${id}.desktop`,
          `install -Dm644 ${project.name}.png /app/share/icons/hicolor/256x256/apps/${project.name}.png`,
        ],
        sources: [
          { type: 'file', path: project.name },
          { type: 'file', path: `${id}.desktop` },
          { type: 'file', path: `${project.name}.png` },
        ],
      },
    ],
    'x-rendrix-version': version,
  };
}

export function appImageFiles(project) {
  const appRun = `#!/bin/sh\nHERE="$(dirname "$(readlink -f "$0")")"\nexec "$HERE/usr/bin/${project.name}" "$@"\n`;
  return {
    appRun,
    desktop: desktopFile(project, { executable: project.name, iconName: project.name }),
  };
}
