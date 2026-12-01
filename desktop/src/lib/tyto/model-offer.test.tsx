// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import { useState } from 'react'
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({
	engine: 'whisper',
	lang: 'auto',
	answered: false,
	models: [] as { path: string; valid: boolean }[],
	navigate: vi.fn(),
	setModelPath: vi.fn(),
}))

vi.mock('react-router-dom', () => ({ useNavigate: () => h.navigate }))
vi.mock('~/lib/model', () => ({ listInstalledModels: async () => h.models }))
vi.mock('./calls-question', () => ({ CallsQuestion: () => <p>вопрос про звонки</p> }))
vi.mock('~/providers/preference', () => ({
	usePreferenceProvider: () => ({ modelMetadata: { capabilities: { engine: h.engine } }, modelOptions: { lang: h.lang }, setModelPath: h.setModelPath }),
}))
vi.mock('~/lib/config-store', () => ({
	usePersisted: () => {
		const [value, setValue] = useState(h.answered)
		return [value, setValue]
	},
}))

import { setLocale } from '~/paraglide/runtime.js'
import { DEFAULT_MODEL } from './model-catalog'
import { HomeNotice } from './model-offer'

beforeAll(() => setLocale('ru-RU', { reload: false }))
beforeEach(() => {
	Object.assign(h, { engine: 'whisper', lang: 'auto', answered: false, models: [] })
	h.navigate.mockReset()
	h.setModelPath.mockReset()
})
afterEach(cleanup)

const show = async () => {
	await act(async () => void render(<HomeNotice />))
}

describe('предложение перейти на GigaAM v4', () => {
	it('«Скачать» открывает загрузку, модель сама не меняется', async () => {
		await show()
		fireEvent.click(screen.getByRole('button', { name: 'Скачать' }))
		expect(h.navigate).toHaveBeenCalledWith('/setup', { state: { downloadURL: DEFAULT_MODEL.url } })
		expect(h.setModelPath).not.toHaveBeenCalled()
	})

	it('если модель уже скачана, «Включить» выбирает ее', async () => {
		h.models = [{ path: `/m/${DEFAULT_MODEL.file}`, valid: true }]
		await show()
		fireEvent.click(screen.getByRole('button', { name: 'Включить' }))
		expect(h.setModelPath).toHaveBeenCalledWith(`/m/${DEFAULT_MODEL.file}`)
		expect(h.navigate).not.toHaveBeenCalled()
	})

	it('«Не сейчас»: больше не предлагает, очередь вопроса про звонки', async () => {
		await show()
		expect(screen.queryByText('вопрос про звонки')).toBeNull()
		fireEvent.click(screen.getByRole('button', { name: 'Не сейчас' }))
		expect(screen.getByText('вопрос про звонки')).toBeTruthy()
	})

	it.each([
		{ engine: 'gigaam' },
		{ lang: 'de' },
		{ answered: true },
	])('не предлагает: %o', async (state) => {
		Object.assign(h, state)
		await show()
		expect(screen.getByText('вопрос про звонки')).toBeTruthy()
	})
})
