// Put the engine and ffmpeg beside the app: node fetch-sidecars.mjs <target triple> [folder]
//
// Both come from our own release, made by tyto-engine.yml. engine.sums names the release on its first
// line and then the SHA-256 of every file, so a replaced file stops the build instead of shipping.
// Node and not a shell script: on Windows runners `bash` may be WSL, and the frontend needs Node anyway.
import { createHash } from 'node:crypto'
import { chmodSync, existsSync, mkdirSync, readFileSync, renameSync, writeFileSync } from 'node:fs'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const here = dirname(fileURLToPath(import.meta.url))
const [target, folder = resolve(here, '../../desktop/src-tauri/binaries')] = process.argv.slice(2)
const [tag, ...lines] = readFileSync(join(here, 'engine.sums'), 'utf-8').split(/\r?\n/).filter(Boolean)
const sums = new Map(lines.map((line) => line.split(/\s+/)).map(([sum, file]) => [file, sum]))
const sha256 = (data) => createHash('sha256').update(data).digest('hex')

async function download(url) {
	for (let attempt = 1; ; attempt++) {
		try {
			const response = await fetch(url)
			if (!response.ok) throw new Error(`HTTP ${response.status}`)
			return Buffer.from(await response.arrayBuffer())
		} catch (error) {
			if (attempt === 5) throw new Error(`${url}: ${error.cause ?? error.message}`)
			console.log(`attempt ${attempt} failed (${error.cause ?? error.message}), trying again`)
			await new Promise((done) => setTimeout(done, attempt * 5000))
		}
	}
}

mkdirSync(folder, { recursive: true })
const exe = target?.includes('windows') ? '.exe' : ''
for (const file of [`tyto-engine-${target}${exe}`, `ffmpeg-${target}${exe}`]) {
	const want = sums.get(file)
	if (!want) throw new Error(`engine.sums has no ${file}: there is no build for ${target}`)
	const path = join(folder, file)
	if (existsSync(path) && sha256(readFileSync(path)) === want) {
		console.log(`${file} is already in place`)
		continue
	}
	const data = await download(`https://github.com/des-e/tyto/releases/download/${tag}/${file}`)
	if (sha256(data) !== want) throw new Error(`${file}: SHA-256 is ${sha256(data)}, expected ${want}`)
	writeFileSync(`${path}.part`, data)
	renameSync(`${path}.part`, path)
	chmodSync(path, 0o755)
	console.log(`installed ${file} from ${tag}`)
}
