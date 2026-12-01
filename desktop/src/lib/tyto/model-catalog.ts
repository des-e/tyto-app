import { modelUrl, type ModelDownload } from '~/lib/config'
import { m } from '~/paraglide/messages.js'

/** The models «Модели» offers by name; anything else is «Своя модель». */
export interface CatalogModel extends ModelDownload {
	file: string
	name: string
	info: () => string
}

const entry = (file: string, name: string, info: () => string, size: number, sha256: string): CatalogModel => ({
	file,
	name,
	info,
	url: modelUrl(file),
	size,
	sha256,
})

/** Installed on the first run. Whisper is an extra download, for the languages GigaAM does not know. */
export const DEFAULT_MODEL = entry(
	'gigaam-v4-e2e-rnnt-f16.gguf',
	'GigaAM v4',
	() => m.modGigaamInfo(),
	482336800,
	'56477b9e7e360595debaeec6e4440a6d551eb917c021bed36725f0260ac56c48',
)

export const MODEL_CATALOG: CatalogModel[] = [
	DEFAULT_MODEL,
	entry(
		'ggml-large-v3-turbo.bin',
		'Whisper Large v3 Turbo',
		() => m.modTurboInfo(),
		1624555275,
		'1fc70f774d38eb169993ac391eea357ef47c88757ef72ee5943879b7e8e2bc69',
	),
	entry(
		'ggml-medium.bin',
		'Whisper Medium',
		() => m.modMediumInfo(),
		1533763059,
		'6c14d5adee5f86394037b4e4e8b59f1673b6cee10e3cf0b11bbdbee79c156208',
	),
]

/** The file name at the end of a path, on either platform. */
export function fileName(path: string): string {
	return path.split(/[\\/]/).pop() ?? path
}

/** What to download: the model behind a link, or the one whose broken file is replaced, or the default. */
export function modelToDownload(link?: string, replacePath?: string): ModelDownload {
	const known = MODEL_CATALOG.find((model) => (link ? model.url === link : replacePath && model.file === fileName(replacePath)))
	if (known) return known
	// A link the user supplied carries no size or hash: the backend still checks the size and the magic bytes.
	return link ? { url: link } : DEFAULT_MODEL
}

/** Of several installed models, the one to pick when none is selected. */
export function preferredModel<T extends { path: string }>(installed: T[]): T | undefined {
	return installed.find((model) => fileName(model.path) === DEFAULT_MODEL.file) ?? installed[0]
}
