import { describe, expect, it } from 'vitest'
import { languageFor, needsVad, type ModelCapabilities, type ModelMetadata } from '~/lib/model'
import { diarizeModelUrl, vadModel } from '~/lib/config'
import { DEFAULT_MODEL, MODEL_CATALOG, modelToDownload, preferredModel } from './model-catalog'

const gigaam = { engine: 'gigaam', requires_vad: true, languages: ['ru', 'en'], language_detection: true } as ModelCapabilities
const turbo = MODEL_CATALOG[1]

describe('модели', () => {
	it('по умолчанию GigaAM v4; все модели с des-e/tyto', () => {
		expect(MODEL_CATALOG[0]).toBe(DEFAULT_MODEL)
		for (const url of [...MODEL_CATALOG.map((model) => model.url), vadModel.url, diarizeModelUrl])
			expect(url).toMatch(/^https:\/\/github\.com\/des-e\/tyto\/releases\/download\/models-1\//)
	})

	it('что качать: по умолчанию, по ссылке из списка, по своей ссылке', () => {
		expect(modelToDownload()).toBe(DEFAULT_MODEL)
		expect(modelToDownload(turbo.url)).toBe(turbo)
		expect(modelToDownload('https://example.com/own.bin')).toEqual({ url: 'https://example.com/own.bin' })
	})

	it('битый файл заменяется той же моделью, а не моделью по умолчанию', () => {
		expect(modelToDownload(undefined, 'C:\\models\\ggml-large-v3-turbo.bin')).toBe(turbo)
	})

	it('из установленных сначала GigaAM', () => {
		const models = [{ path: '/m/ggml-large-v3-turbo.bin' }, { path: `/m/${DEFAULT_MODEL.file}` }]
		expect(preferredModel(models)).toBe(models[1])
		expect(preferredModel(models.slice(0, 1))).toBe(models[0])
		expect(preferredModel([])).toBeUndefined()
	})

	it('пока метаданных нет, детектор речи нужен любому gguf', () => {
		expect(needsVad('/m/a.gguf', null)).toBe(true)
		expect(needsVad('/m/a.bin', null)).toBe(false)
		expect(needsVad('/m/a.gguf', { format: 'gguf', capabilities: { ...gigaam, requires_vad: false } } as ModelMetadata)).toBe(false)
	})

	it('язык, которого модель не знает, меняется на автоопределение', () => {
		expect(languageFor('de', gigaam)).toBe('auto')
		expect(languageFor('ru', gigaam)).toBe('ru')
		expect(languageFor('auto', { ...gigaam, language_detection: false })).toBe('ru')
	})
})
