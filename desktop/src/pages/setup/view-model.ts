import { invoke } from '@tauri-apps/api/core'
import { emit, listen } from '@tauri-apps/api/event'
import { useContext, useEffect, useRef, useState } from 'react'
import { useLocation, useNavigate } from 'react-router-dom'
import { ErrorModalContext } from '~/providers/error-modal'
import { usePreferenceProvider } from '~/providers/preference'
import * as utils from '~/lib/model'
import * as config from '~/lib/config'
import { modelToDownload } from '~/lib/tyto/model-catalog'
import { join } from '@tauri-apps/api/path'
import { toast } from 'sonner'
import { m } from '~/paraglide/messages.js'

export function viewModel() {
	const location = useLocation()
	const [downloadProgress, setDownloadProgress] = useState(0)
	const [isOnline, setIsOnline] = useState<boolean | null>(null)
	// Tyto: which model is downloading now and its raw [current, total] bytes, for lib/tyto/setup-steps.
	const [step, setStep] = useState<'speech' | 'speakers'>('speech')
	const [bytes, setBytes] = useState<[number, number] | null>(null)
	const downloadProgressRef = useRef(0)
	const cancelledRef = useRef(false)
	const { setState: setErrorModal } = useContext(ErrorModalContext)
	const navigate = useNavigate()
	const preference = usePreferenceProvider()

	function handleProgressEvenets() {
		listen('download_progress', (event) => {
			// event.event is the event name (useful if you want to use a single callback fn for multiple event types)
			// event.payload is the payload object
			const [current, total] = event.payload as [number, number]
			const newDownloadProgress = Number(current / total) * 100

			if (newDownloadProgress > downloadProgressRef.current) {
				// for some reason it jumps if not
				setDownloadProgress(newDownloadProgress)
				downloadProgressRef.current = newDownloadProgress
				setBytes([current, total])
			}
		})
	}

	async function readModelMetadata(modelPath: string) {
		return invoke<utils.ModelMetadata>('get_model_metadata', { modelPath }).catch((error) => {
			console.warn('No specialized GGUF metadata available:', error)
			return null
		})
	}

	async function selectDownloadedModel(modelPath: string) {
		const metadata = await readModelMetadata(modelPath)
		if (metadata?.capabilities.requires_vad) await utils.ensureVadModel()
		if (metadata) {
			const lang = utils.languageFor(preference.modelOptions.lang, metadata.capabilities)
			if (lang !== preference.modelOptions.lang) preference.setModelOptions({ ...preference.modelOptions, lang })
		}
		preference.setModelMetadata(metadata)
		preference.setModelPath(modelPath)
	}

	/**
	 * Speakers are on by default, so the first run fetches their model right after the main one, through
	 * the same download as the settings toggle. A failure never blocks setup: speakers switch off and the
	 * user can turn them on later, which offers the download again.
	 */
	async function ensureDiarizeModelOnSetup() {
		if (!preference.diarizeEnabled) return true
		try {
			const modelsFolder = await invoke<string>('get_models_folder')
			const path = await join(modelsFolder, config.diarizeModelFilename)
			if (await utils.isModelFileUsable(path)) return true
			// The first model finished at 100%; without a reset the bar would stay frozen there.
			downloadProgressRef.current = 0
			setDownloadProgress(0)
			setBytes(null)
			setStep('speakers')
			const result = await utils.downloadModel({ url: config.diarizeModelUrl, ...config.diarizeModelIntegrity }, { replacePath: path })
			// null means the user cancelled setup: cancelSetup already navigated away and nothing failed.
			return Boolean(result)
		} catch (error) {
			if (cancelledRef.current) return false
			console.error('[model] Diarization model download failed:', error)
			preference.setDiarizeEnabled(false)
			toast.warning(m.diarizeDownloadFailed())
			return false
		}
	}

	async function downloadModel() {
		handleProgressEvenets()

		try {
			const source = modelToDownload(location?.state?.downloadURL, location?.state?.replacePath)
			console.log(`[model] Downloading from: ${source.url}`)
			// Re-downloading a corrupt model overwrites it in place instead of dropping a
			// second, randomly named copy next to the broken one.
			const path = await utils.downloadModel(source, { replacePath: location?.state?.replacePath })
			if (!path) {
				console.log('[model] Download cancelled')
				return
			}
			await selectDownloadedModel(path)
			await ensureDiarizeModelOnSetup()
			if (cancelledRef.current) return
			navigate('/', { replace: true, state: { disableBack: true } })
		} catch (err) {
			console.error(`[model] Unhandled error:`, err)
			setErrorModal?.({ open: true, log: String(err) })
		}
	}

	async function downloadIfOnline() {
		// Check if online
		const isOnlineResponse = await invoke<boolean>('is_online')
		// If online download model
		if (isOnlineResponse) {
			downloadModel()
		}
		// Update UI
		setIsOnline(isOnlineResponse)
	}

	async function cancelSetup() {
		// Cancel and go to settings
		cancelledRef.current = true
		preference.setSkippedSetup(true)
		emit('abort_download')
		navigate('/#settings', { replace: true, state: { disableBack: true } })
	}

	useEffect(() => {
		downloadIfOnline()
	}, [])

	return {
		navigate,
		cancelSetup,
		setErrorModal,
		downloadProgress,
		downloadIfOnline,
		setDownloadProgress,
		downloadProgressRef,
		isOnline,
		location,
		step,
		bytes,
		speakersEnabled: Boolean(preference.diarizeEnabled),
	}
}
