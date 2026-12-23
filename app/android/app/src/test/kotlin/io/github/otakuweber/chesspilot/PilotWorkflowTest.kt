package io.github.otakuweber.chesspilot

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class PilotWorkflowTest {
    @Test fun tracksWorkflowActiveStatesAndIdleTransition() {
        // IDLE and READY without active engine/auto mode are inactive (allows idle throttling).
        assertFalse(isWorkflowActive("IDLE", false))
        assertFalse(isWorkflowActive("READY", false))

        // Busy/auto flag always marks workflow active.
        assertTrue(isWorkflowActive("IDLE", true))
        assertTrue(isWorkflowActive("READY", true))

        // Every active state machine phase keeps capture and polling responsive.
        for (phase in listOf(
            "INITIALIZING",
            "DETECTING_BOARD",
            "DETECTING_COLOR",
            "ANALYZING",
            "VALIDATING_MOVE",
            "EXECUTING_MOVE",
            "WAITING_FOR_OPPONENT",
        )) {
            assertTrue("Expected $phase to be active", isWorkflowActive(phase, false))
            assertTrue("Expected $phase (busy) to be active", isWorkflowActive(phase, true))
        }

        // Transitioning back to IDLE with engineActive = false stops active processing.
        assertFalse(isWorkflowActive("IDLE", false))
    }
}
