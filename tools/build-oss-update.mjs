#!/usr/bin/env node

import { mkdirSync, readFileSync, statSync, writeFileSync } from 'node:fs'
import { basename, dirname } from 'node:path'

function fail(message) {
  throw new Error(message)
}

function parseArgs(argv) {
  const options = {
    version: '',
    apk: '',
    changelog: 'CHANGELOG.md',
    publicDomain: 'https://dl.clawseed.top',
    githubRepo: 'lzx1413/clawseed',
    out: 'build/update.json',
    notesOut: '',
  }
  const flags = {
    '--version': 'version',
    '--apk': 'apk',
    '--changelog': 'changelog',
    '--public-domain': 'publicDomain',
    '--github-repo': 'githubRepo',
    '--out': 'out',
    '--notes-out': 'notesOut',
  }

  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i]
    if (arg === '--help' || arg === '-h') {
      options.help = true
      continue
    }
    const equals = arg.indexOf('=')
    const flag = equals === -1 ? arg : arg.slice(0, equals)
    const key = flags[flag]
    if (!key) fail(`unknown argument: ${arg}`)
    const value = equals === -1 ? argv[++i] : arg.slice(equals + 1)
    if (value === undefined || value === '') fail(`missing value for ${flag}`)
    options[key] = value
  }
  return options
}

function usage() {
  return [
    'Usage: node tools/build-oss-update.mjs \\',
    '  --version <major.minor.patch> \\',
    '  --apk <path/to/clawseed-<version>-arm64-v8a.apk> \\',
    '  --changelog CHANGELOG.md \\',
    '  --public-domain https://dl.clawseed.top \\',
    '  --github-repo lzx1413/clawseed \\',
    '  --out build/update.json \\',
    '  [--notes-out build/release-notes.md]',
  ].join('\n')
}

function parseVersion(version) {
  const versionName = version.replace(/^[vV]/, '')
  const match = /^(\d+)(?:\.(\d+))?(?:\.(\d+))?$/.exec(versionName)
  if (!match) {
    fail(`version must look like 2.5.4, got: ${version}`)
  }
  const major = Number.parseInt(match[1], 10)
  const minor = Number.parseInt(match[2] ?? '0', 10)
  const patch = Number.parseInt(match[3] ?? '0', 10)
  const versionCode = major * 10000 + minor * 100 + patch
  if (!Number.isSafeInteger(versionCode) || versionCode > 2147483647) {
    fail(`version code is out of range for: ${version}`)
  }
  return { versionName, versionCode }
}

function extractReleaseNotes(markdown, versionName) {
  const lines = markdown.split(/\r?\n/)
  const escaped = versionName.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
  const heading = new RegExp(`^##\\s+v?${escaped}(?:\\s|$)`)
  const start = lines.findIndex((line) => heading.test(line))
  if (start === -1) {
    fail(`CHANGELOG.md has no "## ${versionName}" section`)
  }
  let end = lines.length
  for (let i = start + 1; i < lines.length; i++) {
    if (/^#{1,2}\s/.test(lines[i])) {
      end = i
      break
    }
  }
  const notes = lines.slice(start + 1, end).join('\n').trim()
  if (!notes) {
    fail(`CHANGELOG.md section for ${versionName} is empty`)
  }
  return notes
}

function normalizePublicDomain(value) {
  let url
  try {
    url = new URL(value)
  } catch {
    fail(`invalid public domain: ${value}`)
  }
  if (url.protocol !== 'https:') {
    fail(`public domain must use HTTPS: ${value}`)
  }
  if (url.search || url.hash || (url.pathname !== '/' && url.pathname !== '')) {
    fail(`public domain must not contain a path, query or hash: ${value}`)
  }
  return value.replace(/\/+$/, '')
}

function buildUpdate(options) {
  if (!options.version) fail('missing --version')
  if (!options.apk) fail('missing --apk')

  const { versionName, versionCode } = parseVersion(options.version)
  const expectedApkName = `clawseed-${versionName}-arm64-v8a.apk`
  const apkName = basename(options.apk)
  if (apkName !== expectedApkName) {
    fail(`APK filename must be ${expectedApkName}, got: ${apkName}`)
  }

  let stat
  try {
    stat = statSync(options.apk)
  } catch {
    fail(`APK does not exist: ${options.apk}`)
  }
  if (!stat.isFile()) fail(`APK is not a regular file: ${options.apk}`)
  if (stat.size <= 0) fail(`APK is empty: ${options.apk}`)

  const publicDomain = normalizePublicDomain(options.publicDomain)
  if (!/^[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+$/.test(options.githubRepo)) {
    fail(`GitHub repo must look like owner/name, got: ${options.githubRepo}`)
  }

  const changelog = readFileSync(options.changelog, 'utf8')
  const releaseNotes = extractReleaseNotes(changelog, versionName)

  const update = {
    versionName,
    versionCode,
    downloadUrl: `${publicDomain}/clawseed/apks/${versionName}/${apkName}`,
    fallbackDownloadUrl: `https://github.com/${options.githubRepo}/releases/download/v${versionName}/${apkName}`,
    downloadSize: stat.size,
    releaseNotes,
    htmlUrl: `https://github.com/${options.githubRepo}/releases/tag/v${versionName}`,
  }
  return { update, releaseNotes }
}

function writeOutput(path, content) {
  const directory = dirname(path)
  if (directory && directory !== '.') mkdirSync(directory, { recursive: true })
  writeFileSync(path, content)
}

function main() {
  const options = parseArgs(process.argv.slice(2))
  if (options.help) {
    console.log(usage())
    return
  }
  const { update, releaseNotes } = buildUpdate(options)
  writeOutput(options.out, `${JSON.stringify(update, null, 2)}\n`)
  if (options.notesOut) writeOutput(options.notesOut, `${releaseNotes}\n`)
  console.log(`Wrote ${options.out} for ${update.versionName} (${update.downloadSize} bytes)`)
  if (options.notesOut) console.log(`Wrote ${options.notesOut}`)
}

try {
  main()
} catch (error) {
  console.error(`build-oss-update: ${error instanceof Error ? error.message : String(error)}`)
  process.exit(1)
}
