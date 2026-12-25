// Builds the background service and puts it where Tauri bundles it from.
import { execFileSync } from 'node:child_process';
import { copyFileSync, mkdirSync } from 'node:fs';

const release = process.argv.includes('--release');
const run = (cmd, args) => execFileSync(cmd, args, { cwd: new URL('../..', import.meta.url), stdio: ['ignore', 'pipe', 'inherit'] }).toString();
run('cargo', ['build', '-p', 'openpeak', ...(release ? ['--release'] : [])]);
const target = run('rustc', ['-vV']).match(/host: (.+)/)[1];
const out = new URL('src-tauri/binaries/', import.meta.url);
mkdirSync(out, { recursive: true });
copyFileSync(new URL(`../../target/${release ? 'release' : 'debug'}/openpeak`, import.meta.url), new URL(`openpeak-${target}`, out));
