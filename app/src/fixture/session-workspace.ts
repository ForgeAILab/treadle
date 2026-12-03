import { Keychain } from './keychain';
import { Session } from './model';
import { Token, TokenStore } from './store';

const keychain = new Keychain('treadle');
const cache = new Map<string, string>();

/** How long a session token stays valid. */
export const TOKEN_TTL_MS = 60 * 60 * 1000;

/** The parts of a token the session needs. */
interface Claims {
  subject: string;
  issuedAt: number;
  scopes: string[];
}

function decode(token: Token): Claims {
  const [, body] = token.value.split('.');
  const json = atob(body.replace(/-/g, '+').replace(/_/g, '/'));
  return JSON.parse(json) as Claims;
}

function expired(token: Token): boolean {
  const claims = decode(token);
  return Date.now() - claims.issuedAt > TOKEN_TTL_MS;
}

async function signIn(): Promise<Session | null> {
  const token = await keychain.prompt();
  return token ? new Session(token) : null;
}

async function refresh(store: TokenStore, token: Token): Promise<Session> {
  const next = await store.refresh(token);
  return new Session(next);
}

export async function restore(store: TokenStore) {
  const token = await store.read();
  if (!token) {
    return signIn();
  }
  if (expired(token)) {
    return refresh(store, token);
  }
  return new Session(token);
}

export function scopes(session: Session): string[] {
  return decode(session.token).scopes;
}

export function subject(session: Session): string {
  return decode(session.token).subject;
}

export function canWrite(session: Session): boolean {
  return scopes(session).includes('write');
}

export function canAdmin(session: Session): boolean {
  return scopes(session).includes('admin');
}

function cacheKey(key: string): string {
  return `session:${key}`;
}

export function cached(key: string): string | undefined {
  return cache.get(cacheKey(key));
}

async function save(key: string, value: string) {
  await keychain.write(key, value);
  cache.set(key, value);
}

export async function remember(session: Session): Promise<void> {
  await save('session', session.token.value);
}

export async function signOut(store: TokenStore): Promise<void> {
  await store.clear();
  cache.delete(cacheKey('session'));
  keychain.remove('session');
}

export function describe(session: Session): string {
  const claims = decode(session.token);
  return `${claims.subject} (${claims.scopes.join(', ')})`;
}

export function age(session: Session): number {
  return Date.now() - decode(session.token).issuedAt;
}

export function fresh(session: Session): boolean {
  return age(session) < TOKEN_TTL_MS / 2;
}
