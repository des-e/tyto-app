import { readdirSync, readFileSync, statSync } from 'node:fs'
import { dirname, extname, join, relative, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import { expect, it } from 'vitest'

const root = resolve(dirname(fileURLToPath(import.meta.url)), '../../../../')

/** Everything the app and its build download comes from des-e/tyto. yt-dlp stays official (Denis, 2026-12-01). */
const FOREIGN = /https?:\/\/[^\s"'`)]*(thewh1teagle|vibe-app|vibe-transcribe|huggingface\.co|gyan\.dev|osxexperts|openaipublic)[^\s"'`)]*|gh:\/\/(?!des-e\/tyto\/)[\w-]+\/[^\s"'`)]*|https:\/\/github\.com\/(?!des-e\/tyto\/|yt-dlp\/yt-dlp\/)[^\s"'`)]*\/releases\/[^\s"'`)]*/g
/** Not downloads: the credit to the project Tyto is forked from */
const ALLOWED = ['https://github.com/thewh1teagle/vibe']

function files(path: string): string[] {
	if (!statSync(path).isDirectory()) return [path]
	return readdirSync(path)
		.filter((name) => !['paraglide', 'node_modules', 'target', 'binaries'].includes(name))
		.flatMap((name) => files(join(path, name)))
}

it('никаких чужих адресов загрузки', () => {
	const places = ['desktop/src', 'desktop/src-tauri/src', 'chorefile', 'server/chorefile', 'scripts/tyto/fetch-sidecars.mjs', '.github/workflows/tyto-release.yml']
	const sources = places
		.flatMap((place) => files(join(root, place)))
		.concat(files(join(root, 'desktop/src-tauri')).filter((file) => ['.json', '.nsh'].includes(extname(file))))
		.filter((file) => !/\.test\.tsx?$/.test(file) && /\.(tsx?|rs|json|nsh|yml|mjs)$|chorefile$/.test(file))
	const found = sources.flatMap((file) =>
		[...readFileSync(file, 'utf-8').matchAll(FOREIGN)]
			.map((match) => match[0])
			.filter((url) => !ALLOWED.includes(url))
			.map((url) => `${relative(root, file)}: ${url}`),
	)
	expect(found).toEqual([])
})

it('сборка не берет код из репозиториев Vibe', () => {
	for (const file of ['Cargo.toml', 'Cargo.lock', 'desktop/src-tauri/Cargo.toml', 'crates/meeting-detect/Cargo.toml', 'server/Cargo.lock']) {
		expect(readFileSync(join(root, file), 'utf-8'), file).not.toMatch(/https:\/\/github\.com\/(thewh1teagle|vibe-transcribe)\//)
	}
})
