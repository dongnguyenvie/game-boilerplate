// A stand-in for the matchmaking API in front of a real game node, for the online perf spec
// (netheap.spec.ts). The node runs with `GAME_DIRECTORY=dev`: any match id is a match with an open
// roster, so a ticket signed here is all a page needs (no API, Postgres or Redis). The ticket layout
// mirrors `rb_game_ticket` (sign.rs): version, kid, body length, postcard body, Ed25519 signature.
import { createPrivateKey, createPublicKey, randomBytes, sign, type KeyObject } from 'node:crypto';

import type { Page } from '@playwright/test';

/**
 * A fixed test key, public with this file. Its id is in the load bot range (250–255), which a
 * production node refuses unless GAME_ALLOW_LOADBOT_KEYS is set. A local node must list its public
 * half in `GAME_TICKET_KEYS` (`publicKeyEntry`).
 */
const KID = 250;
const SEED = Buffer.alloc(32, 7);
export const SERVER_ID = 'perf-node';

function privateKey(): KeyObject {
  // PKCS#8 wrapper of a raw Ed25519 seed.
  const der = Buffer.concat([Buffer.from('302e020100300506032b657004220420', 'hex'), SEED]);
  return createPrivateKey({ key: der, format: 'der', type: 'pkcs8' });
}

/** The `GAME_TICKET_KEYS` entry of the test key. */
export function publicKeyEntry(): string {
  const spki = createPublicKey(privateKey()).export({ format: 'der', type: 'spki' });
  return `${KID}:${spki.subarray(-32).toString('base64')}`;
}

/** Postcard's unsigned varint. */
function varint(n: bigint): number[] {
  const out: number[] = [];
  let v = n;
  do {
    const byte = Number(v & 0x7fn);
    v >>= 7n;
    out.push(v > 0n ? byte | 0x80 : byte);
  } while (v > 0n);
  return out;
}

function ticket(matchId: Buffer, slot: number): Buffer {
  const server = Buffer.from(SERVER_ID);
  const body = Buffer.concat([
    matchId,
    randomBytes(16),
    Buffer.from([slot]),
    Buffer.from(varint(BigInt(server.length))),
    server,
    Buffer.from(varint(BigInt(Date.now() + 30_000))),
    Buffer.from(varint(BigInt(randomBytes(6).readUIntLE(0, 6)))), // nonce
  ]);
  const head = Buffer.from([1, KID, body.length & 0xff, body.length >> 8]);
  const signature = sign(null, Buffer.concat([Buffer.from('rbgt1'), head, body]), privateKey());
  return Buffer.concat([head, body, signature]);
}

export const API_BASE = 'http://perf-api.invalid/v1';

/** Answers the lobby's matchmaking calls with a matched ticket for `matchId` and `slot`. */
export async function mockMatchApi(page: Page, serverUrl: string, matchId: Buffer, slot: number): Promise<void> {
  await page.route(`${API_BASE}/**`, async (route) => {
    const match = {
      matchId: matchId.toString('hex'),
      serverUrl,
      slot,
      ticket: ticket(matchId, slot).toString('base64url'),
      ticketExpiresAt: new Date(Date.now() + 30_000).toISOString(),
    };
    const create = route.request().url().endsWith('/matchmaking/requests');
    const body = create ? { requestId: 'perf', status: 'matched', match } : match;
    // The page is cross-origin isolated (COEP), so a mocked cross-origin reply needs CORS headers.
    await route.fulfill({
      status: 200,
      headers: {
        'Access-Control-Allow-Origin': '*',
        'Access-Control-Allow-Headers': '*',
        'Access-Control-Allow-Methods': '*',
      },
      contentType: 'application/json',
      body: JSON.stringify(body),
    });
  });
}
