// @vitest-environment jsdom

import { renderHook } from '@testing-library/react'
import { beforeEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({
	ask: vi.fn(),
	invoke: vi.fn(),
	isModelFileUsable: vi.fn(),
	setDiarizeEnabled: vi.fn(),
	toastError: vi.fn(),
	preference: { diarizeEnabled: true } as Record<string, unknown>,
}))

vi.mock('@tauri-apps/api/core', () => ({ invoke: h.invoke }))
vi.mock('@tauri-apps/api/path', () => ({ join: async (...parts: string[]) => parts.join('/') }))
vi.mock('@tauri-apps/plugin-dialog', () => ({ ask: h.ask }))
vi.mock('sonner', () => ({ toast: { error: h.toastError, success: vi.fn(), warning: vi.fn() } }))
vi.mock('~/lib/model', () => ({ isModelFileUsable: h.isModelFileUsable }))
vi.mock('~/providers/preference', () => ({ usePreferenceProvider: () => h.preference }))
vi.mock('~/providers/toast', () => ({ useToastProvider: () => ({ setMessage: vi.fn(), setOpen: vi.fn(), setProgress: vi.fn() }) }))

import { m } from '~/paraglide/messages.js'
import { useModelGates } from './model-gates'

beforeEach(() => {
	vi.clearAllMocks()
	h.preference = { diarizeEnabled: true, setDiarizeEnabled: h.setDiarizeEnabled }
	h.invoke.mockImplementation(async (command: string) => (command === 'get_models_folder' ? '/models' : { status: 'completed' }))
})

describe('offerDiarizeModel: модель говорящих после обновления', () => {
	it('модель на месте: ничего не спрашивает', async () => {
		h.isModelFileUsable.mockResolvedValue(true)
		const { result } = renderHook(() => useModelGates())
		await result.current.offerDiarizeModel()
		expect(h.ask).not.toHaveBeenCalled()
		expect(h.setDiarizeEnabled).not.toHaveBeenCalled()
	})

	it('модели нет, согласие: скачивает новую, говорящие остаются включены', async () => {
		h.isModelFileUsable.mockResolvedValue(false)
		h.ask.mockResolvedValue(true)
		const { result } = renderHook(() => useModelGates())
		await result.current.offerDiarizeModel()
		expect(h.ask).toHaveBeenCalledWith(m.diarizeModelUpdate(), expect.anything())
		expect(h.invoke).toHaveBeenCalledWith('download_model', expect.objectContaining({ path: '/models/nemotron-3-diarization.q8_0.gguf' }))
		expect(h.setDiarizeEnabled).not.toHaveBeenCalled()
	})

	it('модели нет, отказ: говорящие выключаются, вопрос не вернётся', async () => {
		h.isModelFileUsable.mockResolvedValue(false)
		h.ask.mockResolvedValue(false)
		const { result } = renderHook(() => useModelGates())
		await result.current.offerDiarizeModel()
		expect(h.invoke).not.toHaveBeenCalledWith('download_model', expect.anything())
		expect(h.setDiarizeEnabled).toHaveBeenCalledWith(false)
	})

	it('скачивание упало: говорящие выключаются, ошибка видна', async () => {
		h.isModelFileUsable.mockResolvedValue(false)
		h.ask.mockResolvedValue(true)
		h.invoke.mockImplementation(async (command: string) => {
			if (command === 'get_models_folder') return '/models'
			throw new Error('network')
		})
		const { result } = renderHook(() => useModelGates())
		await result.current.offerDiarizeModel()
		expect(h.setDiarizeEnabled).toHaveBeenCalledWith(false)
		expect(h.toastError).toHaveBeenCalledWith(m.diarizeDownloadFailed())
	})

	it('говорящие выключены: не трогает', async () => {
		h.preference = { diarizeEnabled: false, setDiarizeEnabled: h.setDiarizeEnabled }
		const { result } = renderHook(() => useModelGates())
		await result.current.offerDiarizeModel()
		expect(h.isModelFileUsable).not.toHaveBeenCalled()
	})
})
