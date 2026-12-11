package dev.clawseed.demo.ui.chat

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class WorkspacePathTest {

    @Test
    fun computesParentOfAbsolutePaths() {
        assertEquals("/data", parentPath("/data/workspace"))
        assertEquals("/", parentPath("/data"))
        assertNull(parentPath("/"))
        assertNull(parentPath(""))
        assertEquals("/storage/emulated", parentPath("/storage/emulated/0/"))
        assertEquals("/storage/emulated/0", parentPath("/storage/emulated/0/Download"))
    }
}