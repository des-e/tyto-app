import { beforeAll, describe, expect, it } from 'vitest'
import { setLocale } from '~/paraglide/runtime.js'
import { DEFAULT_REPLACEMENTS, upgradeReplacements, dictionaryEntries, dictionaryRoom, parseDictionary, PROMPT_TOKENS, serializeDictionary, withHeard, wordTokens, wordsLabel } from './dictionary'

beforeAll(() => setLocale('ru-RU', { reload: false }))

describe('словарь', () => {
	it('слова из подсказки: запятые, точки с запятой и строки; пустые и повторы убираются', () => {
		expect(parseDictionary('Битрикс24, Телемост;\n  ЮKassa ,,телемост\n\nДенис  Елисеев')).toEqual(['Битрикс24', 'Телемост', 'ЮKassa', 'Денис Елисеев'])
		expect(parseDictionary(undefined)).toEqual([])
	})

	it('хранится через запятую', () => {
		expect(serializeDictionary(['CRM', ' Tyto ', 'crm'])).toBe('CRM, Tyto')
	})

	it('кириллица дороже латиницы', () => {
		expect(wordTokens('Телемост')).toBeGreaterThan(wordTokens('Telemost'))
	})

	it('сколько еще поместится', () => {
		expect(dictionaryRoom([]).more).toBe(PROMPT_TOKENS / 4)
		const words = ['Битрикс24', 'Телемост', 'ЮKassa', 'Денис Елисеев', 'Ольга Смирнова', 'ExtremeCode', 'CRM', 'Tyto']
		const room = dictionaryRoom(words)
		expect(room.used).toBeGreaterThan(0)
		expect(room.more).toBeGreaterThan(20)
		expect(room.more).toBeLessThan(60)
		expect(dictionaryRoom(Array(120).fill('Электрокардиограмма')).more).toBe(0)
	})

	it('слова подсказки и слова с вариантами — один список без повторов', () => {
		const replacements = [
			{ word: '1С', heard: ['один эс'] },
			{ word: 'CRM', heard: ['срм'] },
		]
		expect(dictionaryEntries('crm, Tyto', replacements)).toEqual([
			{ word: 'crm', heard: ['срм'] },
			{ word: 'Tyto', heard: [] },
			{ word: '1С', heard: ['один эс'] },
		])
		expect(dictionaryEntries('', undefined)).toEqual([])
	})

	it('варианты слова: задать, заменить, убрать', () => {
		const one = withHeard([], 'Tyto', 'тито, тайто, Тито')
		expect(one).toEqual([{ word: 'Tyto', heard: ['тито', 'тайто'] }])
		expect(withHeard(one, 'tyto', '')).toEqual([])
		expect(withHeard(one, 'CRM', 'срм')).toHaveLength(2)
	})

	it('встроенные варианты не задевают обычную речь', () => {
		const heard = DEFAULT_REPLACEMENTS.flatMap((entry) => entry.heard)
		expect(heard).not.toContain('один с')
		expect(new Set(heard).size).toBe(heard.length)
	})

	it('старый словарь получает новые встроенные варианты, удаленное не возвращается', () => {
		const since = { 2: [{ word: 'CRM', heard: ['сиэрм'] }], 3: [{ word: '1С', heard: ['один эсочка'] }] }
		const saved = [
			{ word: 'crm', heard: ['срм'] },
			{ word: 'Tyto', heard: ['тито'] },
		]
		expect(upgradeReplacements(saved, 1, since)).toEqual([
			{ word: 'crm', heard: ['срм', 'сиэрм'] },
			{ word: 'Tyto', heard: ['тито'] },
		])
		expect(upgradeReplacements(saved, 2, since)).toEqual(saved)
		expect(upgradeReplacements([{ word: 'CRM', heard: ['СИЭРМ'] }], 1, since)[0].heard).toEqual(['СИЭРМ'])
	})

	it('встроенный список и его история согласованы', () => {
		const all = DEFAULT_REPLACEMENTS.flatMap((entry) => entry.heard)
		expect(all).toContain('сиэрм')
		expect(all).toContain('сиэрэм')
	})

	it('число слов по-русски', () => {
		expect([1, 3, 12, 21].map(wordsLabel)).toEqual(['1 слово', '3 слова', '12 слов', '21 слово'])
	})
})
