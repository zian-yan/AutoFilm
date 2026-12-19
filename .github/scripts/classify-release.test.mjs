import test from 'node:test';
import assert from 'node:assert/strict';
import { classify } from './classify-release.mjs';

test('stable version tag publishes latest', () => {
  assert.deepEqual(classify('push', 'tag', 'v4.1.0'), { channel: 'stable', prerelease: 'false', publish_release: 'true' });
});

test('prerelease tag never enters stable channel', () => {
  assert.deepEqual(classify('push', 'tag', 'v4.1.0-rc.1'), { channel: 'prerelease', prerelease: 'true', publish_release: 'true' });
});

test('manual dispatch is edge only even when ref is a version tag', () => {
  assert.deepEqual(classify('workflow_dispatch', 'tag', 'v4.1.0'), { channel: 'edge', prerelease: 'false', publish_release: 'false' });
});

test('malformed tags fail', () => {
  for (const tag of ['v4.1', 'v4.1.0.1', 'v4.1.0-01', '4.1.0', 'v4.1.0+build']) {
    assert.throws(() => classify('push', 'tag', tag), /invalid release tag/);
  }
});
