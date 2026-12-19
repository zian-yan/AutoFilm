#!/usr/bin/env node
// Classify a release workflow run into stable / prerelease / edge.
// Exits non-zero for malformed tags so they cannot publish anything.

const STABLE = /^v(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/;
const PRERELEASE = /^v(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)-(?:0|[1-9]\d*|\d*[A-Za-z-][0-9A-Za-z-]*)(?:\.(?:0|[1-9]\d*|\d*[A-Za-z-][0-9A-Za-z-]*))*$/;

export function classify(eventName, refType, refName) {
  if (eventName === 'workflow_dispatch') {
    return { channel: 'edge', prerelease: 'false', publish_release: 'false' };
  }
  if (eventName !== 'push' || refType !== 'tag') {
    throw new Error('release builds require an explicit version tag push or workflow_dispatch');
  }
  if (STABLE.test(refName)) {
    return { channel: 'stable', prerelease: 'false', publish_release: 'true' };
  }
  if (PRERELEASE.test(refName)) {
    return { channel: 'prerelease', prerelease: 'true', publish_release: 'true' };
  }
  throw new Error(`invalid release tag: ${refName}`);
}

import { pathToFileURL } from 'node:url';
if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    const out = classify(process.env.EVENT_NAME || '', process.env.REF_TYPE || '', process.env.REF_NAME || '');
    for (const [key, value] of Object.entries(out)) {
      if (process.env.GITHUB_OUTPUT) {
        const fs = await import('node:fs');
        fs.appendFileSync(process.env.GITHUB_OUTPUT, `${key}=${value}\n`);
      }
      console.log(`${key}=${value}`);
    }
  } catch (error) {
    console.error(`::error::${error.message}`);
    process.exit(1);
  }
}
