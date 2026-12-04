package dev.clawseed.demo.ui.settings

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.tomlj.Toml

class MemoryDownloadOfferTest {
    @Test fun firstUseAndExistingSearchChoices() {
        assertTrue(shouldOfferMemoryDownload(Toml.parse("[memory]\nauto_save = true")))
        listOf(
            "memory.search_mode = \"Bm25\"",
            "memory.embedding_provider = \"local\"",
            "memory.embedding_provider = \"custom:https://example.org/v1\"",
            "[[providers.embedding_routes]]\nmodel = \"embedding\"",
            "memory.backend = \"none\"",
        ).forEach { config -> assertFalse(config, shouldOfferMemoryDownload(Toml.parse(config))) }
    }
}
