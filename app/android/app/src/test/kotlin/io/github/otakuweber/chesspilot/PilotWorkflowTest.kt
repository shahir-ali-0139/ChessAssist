package io.github.otakuweber.chesspilot

import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test

class PilotWorkflowTest {
    @Test fun tracksWorkflowActiveStatesAndIdleTransition() {
        val idle = JSONObject().put("workflow_state", "IDLE").put("busy", false).put("auto_mode", false)
        PilotRuntime.updateFromState(idle)
        assertFalse(PilotRuntime.isWorkflowActive())
        assertEquals("IDLE", PilotRuntime.workflowState)

        val ready = JSONObject().put("workflow_state", "READY").put("busy", false).put("auto_mode", false)
        PilotRuntime.updateFromState(ready)
        assertFalse(PilotRuntime.isWorkflowActive())

        for (phase in listOf(
            "INITIALIZING",
            "DETECTING_BOARD",
            "DETECTING_COLOR",
            "ANALYZING",
            "VALIDATING_MOVE",
            "EXECUTING_MOVE",
            "WAITING_FOR_OPPONENT",
        )) {
            val active = JSONObject().put("workflow_state", phase).put("busy", true).put("auto_mode", true)
            PilotRuntime.updateFromState(active)
            assertTrue("Expected $phase to be active", PilotRuntime.isWorkflowActive())
            assertEquals(phase, PilotRuntime.workflowState)
        }

        // STOP resets state to IDLE.
        PilotRuntime.updateFromState(idle)
        assertFalse(PilotRuntime.isWorkflowActive())
    }
}
