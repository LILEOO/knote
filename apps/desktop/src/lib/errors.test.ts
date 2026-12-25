import assert from 'node:assert/strict';
import { test } from 'node:test';
import { CoreApiError, toCoreApiError } from './errors.ts';

test('maps structured Tauri IPC conflict and access_denied payloads to CoreApiError', () => {
  const conflict = toCoreApiError({
    status: 409,
    code: 'conflict',
    message: 'note modified externally',
  });
  assert.ok(conflict instanceof CoreApiError);
  assert.equal(conflict.status, 409);
  assert.equal(conflict.code, 'conflict');
  assert.equal(conflict.message, 'note modified externally');

  const denied = toCoreApiError({
    status: 403,
    code: 'access_denied',
    message: 'path is in hard-deny zone',
  });
  assert.ok(denied instanceof CoreApiError);
  assert.equal(denied.status, 403);
  assert.equal(denied.code, 'access_denied');
  assert.equal(denied.message, 'path is in hard-deny zone');
});

test('passes through CoreApiError and wraps strings or Error instances', () => {
  const existing = new CoreApiError('already typed', 404, 'not_found');
  assert.equal(toCoreApiError(existing), existing);

  const fromString = toCoreApiError('boom');
  assert.ok(fromString instanceof CoreApiError);
  assert.equal(fromString.status, 500);
  assert.equal(fromString.code, 'internal_error');
  assert.equal(fromString.message, 'boom');
});
