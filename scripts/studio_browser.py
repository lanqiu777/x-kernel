"""Optional browser regression test. Run after building x-studio."""
import json
import os
import signal
import subprocess
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

from studio_demo import fixture, studio
from providers import Provider, KEY, setup


def main():
    with fixture() as profile, studio(profile) as (_, url), sync_playwright() as pw:
        browser = pw.chromium.launch(executable_path=os.getenv("CHROMIUM_BIN"))
        page = browser.new_page(viewport={"width": 1270, "height": 800})
        page.set_default_timeout(8000)
        errors = []
        page.on("response", lambda response: errors.append(
            f"{response.status} {response.url.split('#')[0]}"
        ) if response.status >= 400 else None)
        page.on("pageerror", lambda err: errors.append(str(err)))
        page.on("console", lambda msg: errors.append(msg.text) if msg.type == "error" else None)

        def capture(name):
            if directory := os.getenv("STUDIO_SCREENSHOTS"):
                page.screenshot(path=Path(directory) / (name + ".png"))

        def button(name):
            return page.get_by_role("button", name=name)

        page.goto(url)
        expect(page.get_by_text("本地服务已连接")).to_be_visible()
        assert "#" not in page.url
        assert page.locator('link[rel="icon"]').get_attribute("href").startswith("data:image/svg+xml")
        capture("home")
        button("整理发布清单").click()
        field = page.get_by_role("textbox", name="输入消息")
        expect(field).not_to_be_empty()
        field.fill("帮我整理发布清单")
        field.press("Shift+Enter")
        expect(field).to_have_value("帮我整理发布清单\n")
        field.press("Enter")
        expect(page.locator(".assistant")).to_have_count(1)
        field.fill("请展开第二条")
        button("发送").click()
        expect(page.locator(".assistant")).to_have_count(2)
        expect(page.locator(".assistant").last).to_contain_text("第 2 轮")
        capture("conversation")
        button("Agent 成员").click()
        expect(page.locator(".record").first).to_contain_text("root")
        page.get_by_role("dialog").get_by_text("运行事件").click()
        expect(page.locator(".record").first).to_contain_text("#")
        page.keyboard.press("Escape")
        field.fill("保留这份草稿")
        button("新建会话").click()
        page.keyboard.press("Control+k")
        search = page.get_by_role("textbox", name="搜索会话")
        expect(search).to_be_focused()
        search.fill("没有这个标题")
        expect(page.get_by_text("没有匹配的会话")).to_be_visible()
        search.fill("清单")
        page.locator(".history").first.click()
        expect(field).to_have_value("保留这份草稿")
        button("切换主题").click()
        page.reload()
        expect(page.locator("html")).to_have_attribute("data-theme", "dark")
        expect(page.locator(".assistant")).to_have_count(2)
        button("开发者 Wiki").click()
        expect(page.locator(".manual h1")).to_contain_text("中文 Wiki")
        page.locator(".pages nav button").nth(6).click()
        expect(page.locator(".manual h1")).to_contain_text("会话 API")
        capture("wiki")
        page.locator(".manual article .link").first.click()
        expect(page.locator(".manual h1")).to_contain_text("中文 Wiki")
        page.keyboard.press("Escape")
        page.set_viewport_size({"width": 390, "height": 780})
        button("切换导航").click()
        button("新建会话").click()
        capture("mobile")
        assert page.evaluate("document.documentElement.scrollWidth === window.innerWidth")
        button("切换导航").click()
        page.locator(".history").first.click()
        expect(page.locator(".assistant")).to_have_count(2)
        assert not errors, errors
        with subprocess.Popen(["target/debug/x-studio", "--demo"], stdout=subprocess.PIPE, text=True) as demo:
            try:
                page.set_viewport_size({"width": 1200, "height": 780})
                page.goto(demo.stdout.readline().strip())
                expect(page.get_by_text("本地服务已连接")).to_be_visible()
                field.fill("团队发布演练")
                button("发送").click()
                expect(page.locator(".preview")).to_be_visible()
                expect(page.locator(".assistant")).to_have_count(1)
                expect(page.locator(".preview")).to_have_count(0)
                button("Agent 成员").click()
                expect(page.locator(".agent-node")).to_have_count(3)
                capture("topology")
                button("折叠成员").click()
                expect(page.locator(".agent-node")).to_have_count(1)
                button("展开成员").click()
                button("查看调用").nth(1).click()
                expect(page.locator(".tool-call")).to_have_count(1)
                expect(page.locator(".tool-call")).to_contain_text("workspace_read")
                page.keyboard.press("Escape")
                button("工具调用").click()
                expect(page.locator(".tool-call")).to_have_count(3)
                capture("tools")
                page.keyboard.press("Escape")
                field.fill("第二轮只留在原会话")
                button("发送").click()
                expect(page.locator(".assistant")).to_have_count(2)
                button("从回答 1 创建分支").click()
                page.get_by_label("分支名称").fill("独立方案")
                page.get_by_role("dialog").get_by_role("button", name="创建分支").click()
                expect(page.locator(".top strong")).to_have_text("独立方案")
                expect(page.locator(".assistant")).to_have_count(1)
                capture("branch")
                button("返回原会话").click()
                expect(page.locator(".assistant")).to_have_count(2)
                assert not errors, errors
            finally:
                demo.send_signal(signal.SIGINT)
                demo.wait(timeout=18)
        with fixture(Provider) as config, setup(config.parent / "data") as api:
            endpoint = json.loads(config.read_text())["model"]["endpoint"].removesuffix("/chat")
            page.goto(api.base + "#token=" + api.token)
            button("先配置模型").click()
            page.get_by_label("配置名称").fill("本地测试")
            secret = page.get_by_label("API Key", exact=True)
            secret.fill("must-be-cleared")
            page.get_by_label("服务地址").fill(endpoint + "/locked")
            expect(secret).to_have_value("")
            capture("settings")
            secret.fill(KEY)
            button("测试连接").click()
            expect(page.get_by_text("连接成功", exact=False)).to_be_visible()
            button("保存配置").click()
            button("用于新会话").click()
            for name in ("研发", "独立想法"):
                field.fill(name)
                field.press("Enter")
                expect(page.locator(".top strong")).to_have_text(name)
                expect(page.locator(".assistant")).to_have_count(1)
                if name == "研发":
                    button("新建会话").click()
            button("会话协作").click()
            page.get_by_label("上级会话").select_option(index=1)
            button("保存关系").click()
            expect(page.get_by_text("协作关系已保存")).to_be_visible()
            capture("relations")
            button("写消息").click()
            page.get_by_label("接收会话").select_option(index=1)
            button("引用最近回答").click()
            expect(page.get_by_label("消息内容")).not_to_be_empty()
            page.get_by_label("消息内容").fill("仅转交这条结论")
            button("发送到收件箱").click()
            expect(page.get_by_text("已发送，等待接收方确认")).to_be_visible()
            button("关闭协作").click()
            button("协作树").click()
            expect(page.locator(".session-tree ol .history")).to_have_count(1)
            page.locator(".history").filter(has_text="研发").click()
            expect(page.locator(".top strong")).to_have_text("研发")
            button("会话协作").click()
            button("收件箱").click()
            expect(page.get_by_text("仅转交这条结论")).to_be_visible()
            capture("mail")
            page.set_viewport_size({"width": 390, "height": 780})
            capture("mobile-mail")
            button("接收并执行").click()
            expect(page.locator(".assistant")).to_have_count(2)
            assert KEY not in page.evaluate("JSON.stringify([localStorage,sessionStorage])")
            assert not errors, errors
            print("PASS: model setup, test, isolated sessions, lead tree, approval and follow-up")
        browser.close()
        print("Studio browser OK: navigation, drafts, follow-up, panels, Wiki, theme, mobile")


if __name__ == "__main__":
    main()
