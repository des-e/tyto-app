"""«Словарь» with spellings (GigaAM v4) in browser mode. Run `npx vite --port 5191` in desktop/, then this file."""
import os
from playwright.sync_api import sync_playwright

EXE = os.path.expanduser("~/AppData/Local/ms-playwright/chromium-1234/chrome-win64/chrome.exe")
HERE = os.path.dirname(os.path.abspath(__file__))
with sync_playwright() as p:
    for dark in (False, True):
        b = p.chromium.launch(executable_path=EXE)
        pg = b.new_page(viewport={"width": 1200, "height": 800}, locale="ru-RU", color_scheme="dark" if dark else "light")
        pg.add_init_script("localStorage.setItem('PARAGLIDE_LOCALE', 'ru-RU');")
        errors = []
        pg.on("console", lambda m: errors.append(m.text) if m.type == "error" else None)
        pg.goto("http://localhost:5191/")
        pg.wait_for_timeout(6000)
        pg.evaluate("document.getElementById('__vibe-mock-toolbar')?.remove()")
        pg.get_by_text("Настройки", exact=True).first.click(); pg.wait_for_timeout(1000)
        pg.get_by_role("navigation", name="Настройки").get_by_role("button", name="Распознавание", exact=True).click(); pg.wait_for_timeout(700)
        pg.get_by_role("button", name="Открыть словарь").click(); pg.wait_for_timeout(600)
        name = "dark" if dark else "light"
        pg.screenshot(path=f"{HERE}/1-{name}.png")
        pg.get_by_placeholder("Новое слово").fill("Битрикс24")
        pg.get_by_role("button", name="Добавить", exact=True).click(); pg.wait_for_timeout(400)
        pg.locator("#dict-heard").fill("битрикс 24, битрекс"); pg.keyboard.press("Enter"); pg.wait_for_timeout(400)
        pg.get_by_role("button", name="1С", exact=False).first.click(); pg.wait_for_timeout(400)
        pg.screenshot(path=f"{HERE}/2-{name}.png")
        print([x.inner_text() for x in pg.locator(".tyto-dict-chip").all()], errors[:4])
        b.close()
