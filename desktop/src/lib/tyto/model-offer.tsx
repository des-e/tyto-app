import { useEffect, useState } from 'react'
import { useNavigate } from 'react-router-dom'
import { m } from '~/paraglide/messages.js'
import { Button } from '~/components/ui/button'
import { CONFIG_KEYS } from '~/lib/config-keys'
import { usePersisted } from '~/lib/config-store'
import { listInstalledModels } from '~/lib/model'
import { usePreferenceProvider } from '~/providers/preference'
import { CallsQuestion } from './calls-question'
import { DEFAULT_MODEL, fileName } from './model-catalog'

/**
 * The one notice on the main screen. Whoever updates from 0.2 still has Whisper selected: Tyto offers
 * the new model once and never switches by itself. After that answer the calls question gets its turn.
 */
export function HomeNotice() {
	const preference = usePreferenceProvider()
	const navigate = useNavigate()
	const [answered, setAnswered] = usePersisted<boolean>(CONFIG_KEYS.modelOfferAnswered, false)
	const [installed, setInstalled] = useState<string | null>(null)

	const { modelMetadata, modelOptions } = preference
	// Someone who set another language needs Whisper.
	const offer = !answered && modelMetadata?.capabilities.engine === 'whisper' && ['auto', 'ru'].includes(modelOptions.lang)

	useEffect(() => {
		if (!offer) return
		listInstalledModels()
			.then((models) => setInstalled(models.find((model) => model.valid && fileName(model.path) === DEFAULT_MODEL.file)?.path ?? null))
			.catch(console.error)
	}, [offer])

	if (!offer) return <CallsQuestion />

	function accept() {
		setAnswered(true)
		if (installed) preference.setModelPath(installed)
		else navigate('/setup', { state: { downloadURL: DEFAULT_MODEL.url } })
	}

	return (
		<section aria-labelledby="tyto-model-offer" className="tyto-pending-row">
			<div className="min-w-[200px] flex-1 text-start">
				<h2 id="tyto-model-offer" className="text-[14px] font-medium text-foreground">
					{m.modelOfferTitle()}
				</h2>
				<p className="mt-0.5 text-[12.5px] text-muted-foreground">{m.modelOfferInfo()}</p>
			</div>
			<Button size="sm" onClick={accept}>
				{installed ? m.modelOfferSwitch() : m.modelOfferDownload()}
			</Button>
			<Button variant="ghost" size="sm" onClick={() => setAnswered(true)}>
				{m.modelOfferNo()}
			</Button>
		</section>
	)
}
