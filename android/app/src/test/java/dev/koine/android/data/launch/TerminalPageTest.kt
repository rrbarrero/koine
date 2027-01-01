package dev.koine.android.data.launch

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** Invented data. */
class TerminalPageTest {
    private val page = "https://bus.example.com/#/terminal/team%3Abox/koine-claude-web-1"

    @Test
    fun onlyTheTerminalStaysInTheApp() {
        assertTrue(TerminalPage.isTerminal(page))
        for (other in listOf("https://bus.example.com/", "https://bus.example.com/#/chat/x", "https://bus.example.com/#")) {
            assertFalse(other, TerminalPage.isTerminal(other))
        }
    }

    @Test
    fun onlyThePanelsOwnOriginIsFollowed() {
        assertTrue(TerminalPage.sameOrigin(page, "https://BUS.example.com:443/app.js"))
        for (other in listOf(
            "http://bus.example.com/", "https://bus.example.com:8443/", "https://bus.example.com.evil.example/",
            "https://bus.example.com" + "@evil.example/", "https://evil.example/#https://bus.example.com/", "file:///etc/hosts", "intent://x", "",
        )) assertFalse(other, TerminalPage.sameOrigin(page, other))
    }

    @Test
    fun theCookieKeepsItsAttributes() {
        val cookie = TerminalPage.cookie("abc")
        for (part in listOf("koine_session=abc", "Secure", "HttpOnly", "SameSite=Strict", "Path=/")) assertTrue(part in cookie.split("; "))
    }
}
