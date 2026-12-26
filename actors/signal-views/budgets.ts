// The unsigned builder accepts only local TypeScript. The fixture test checks this
// snapshot against contracts/frontend-performance-budgets.json on every Pack build.
const budgets = {
  "population": {
    "surface": "desktop",
    "engine": "blink"
  },
  "min_samples": 20,
  "min_delivery_ratio": 0.8,
  "duration_slos": [
    {
      "id": "PERF-PROD-01",
      "operation": "session.switch",
      "milestone": "shell",
      "source": "memory",
      "pass_p95_ms": 33,
      "warn_p95_ms": null,
      "breach_p95_ms": null
    },
    {
      "id": "PERF-PROD-01",
      "operation": "session.switch",
      "milestone": "shell",
      "source": "replica",
      "pass_p95_ms": 33,
      "warn_p95_ms": null,
      "breach_p95_ms": null
    },
    {
      "id": "PERF-PROD-01",
      "operation": "session.switch",
      "milestone": "first_screen",
      "source": "memory",
      "pass_p95_ms": 100,
      "warn_p95_ms": 150,
      "breach_p95_ms": 150
    },
    {
      "id": "PERF-PROD-01",
      "operation": "session.switch",
      "milestone": "first_screen",
      "source": "replica",
      "pass_p95_ms": 100,
      "warn_p95_ms": 150,
      "breach_p95_ms": 150
    },
    {
      "id": "PERF-PROD-02",
      "operation": "transcript.scrollback",
      "milestone": "end",
      "source": "unknown",
      "pass_p95_ms": 400,
      "warn_p95_ms": 750,
      "breach_p95_ms": 750
    },
    {
      "id": "PERF-PROD-02",
      "operation": "transcript.scrollback",
      "milestone": "mount_wait",
      "source": "unknown",
      "pass_p95_ms": 100,
      "warn_p95_ms": 300,
      "breach_p95_ms": 300
    },
    {
      "id": "PERF-PROD-05",
      "operation": "main_thread_stall",
      "milestone": "active",
      "source": "unknown",
      "pass_p95_ms": 500,
      "warn_p95_ms": 500,
      "breach_p95_ms": 500,
      "recurring_over_ms": 500,
      "recurring_count": 2
    },
    {
      "id": "PERF-PROD-06",
      "operation": "ui.response",
      "milestone": "paint",
      "source": "unknown",
      "kinds": [
        "overlay",
        "view"
      ],
      "pass_p95_ms": 100,
      "warn_p95_ms": 100,
      "breach_p95_ms": 250
    }
  ],
  "webkit_cohorts": [
    {
      "population": {
        "surface": "desktop",
        "engine": "webkit"
      },
      "duration_slos": [
        {
          "id": "PERF-PROD-01-WEBKIT",
          "operation": "session.switch",
          "milestone": "shell",
          "source": "memory",
          "pass_p95_ms": 33,
          "warn_p95_ms": null,
          "breach_p95_ms": 250
        },
        {
          "id": "PERF-PROD-01-WEBKIT",
          "operation": "session.switch",
          "milestone": "shell",
          "source": "replica",
          "pass_p95_ms": 33,
          "warn_p95_ms": null,
          "breach_p95_ms": 150
        },
        {
          "id": "PERF-PROD-01-WEBKIT",
          "operation": "session.switch",
          "milestone": "first_screen",
          "source": "memory",
          "pass_p95_ms": 100,
          "warn_p95_ms": null,
          "breach_p95_ms": 150
        },
        {
          "id": "PERF-PROD-01-WEBKIT",
          "operation": "session.switch",
          "milestone": "first_screen",
          "source": "replica",
          "pass_p95_ms": 100,
          "warn_p95_ms": null,
          "breach_p95_ms": 500
        },
        {
          "id": "PERF-PROD-02-WEBKIT",
          "operation": "transcript.scrollback",
          "milestone": "end",
          "source": "unknown",
          "pass_p95_ms": 400,
          "warn_p95_ms": null,
          "breach_p95_ms": 500
        },
        {
          "id": "PERF-PROD-02-WEBKIT",
          "operation": "transcript.scrollback",
          "milestone": "mount_wait",
          "source": "unknown",
          "pass_p95_ms": 100,
          "warn_p95_ms": null,
          "breach_p95_ms": 400
        },
        {
          "id": "PERF-PROD-05-WEBKIT",
          "operation": "main_thread_stall",
          "milestone": "active",
          "source": "unknown",
          "pass_p95_ms": 50,
          "warn_p95_ms": null,
          "breach_p95_ms": 300,
          "recurring_over_ms": 500,
          "recurring_count": 2
        },
        {
          "id": "PERF-PROD-06-WEBKIT",
          "operation": "ui.response",
          "milestone": "paint",
          "source": "unknown",
          "kinds": [
            "overlay"
          ],
          "pass_p95_ms": 50,
          "warn_p95_ms": null,
          "breach_p95_ms": 500
        },
        {
          "id": "PERF-PROD-06-WEBKIT",
          "operation": "ui.response",
          "milestone": "paint",
          "source": "unknown",
          "kinds": [
            "view"
          ],
          "pass_p95_ms": 50,
          "warn_p95_ms": null,
          "breach_p95_ms": 500
        }
      ]
    },
    {
      "population": {
        "surface": "mobile",
        "engine": "webkit"
      },
      "duration_slos": [
        {
          "id": "PERF-PROD-01-WEBKIT",
          "operation": "session.switch",
          "milestone": "shell",
          "source": "memory",
          "pass_p95_ms": 33,
          "warn_p95_ms": null,
          "breach_p95_ms": 200
        },
        {
          "id": "PERF-PROD-01-WEBKIT",
          "operation": "session.switch",
          "milestone": "shell",
          "source": "replica",
          "pass_p95_ms": 33,
          "warn_p95_ms": null,
          "breach_p95_ms": 75
        },
        {
          "id": "PERF-PROD-01-WEBKIT",
          "operation": "session.switch",
          "milestone": "first_screen",
          "source": "memory",
          "pass_p95_ms": 100,
          "warn_p95_ms": null,
          "breach_p95_ms": 150
        },
        {
          "id": "PERF-PROD-01-WEBKIT",
          "operation": "session.switch",
          "milestone": "first_screen",
          "source": "replica",
          "pass_p95_ms": 100,
          "warn_p95_ms": null,
          "breach_p95_ms": 200
        },
        {
          "id": "PERF-PROD-02-WEBKIT",
          "operation": "transcript.scrollback",
          "milestone": "end",
          "source": "unknown",
          "pass_p95_ms": 400,
          "warn_p95_ms": null,
          "breach_p95_ms": 500
        },
        {
          "id": "PERF-PROD-02-WEBKIT",
          "operation": "transcript.scrollback",
          "milestone": "mount_wait",
          "source": "unknown",
          "pass_p95_ms": 100,
          "warn_p95_ms": null,
          "breach_p95_ms": 200
        },
        {
          "id": "PERF-PROD-05-WEBKIT",
          "operation": "main_thread_stall",
          "milestone": "active",
          "source": "unknown",
          "pass_p95_ms": 50,
          "warn_p95_ms": null,
          "breach_p95_ms": 200,
          "recurring_over_ms": 500,
          "recurring_count": 2
        },
        {
          "id": "PERF-PROD-06-WEBKIT",
          "operation": "ui.response",
          "milestone": "paint",
          "source": "unknown",
          "kinds": [
            "overlay"
          ],
          "pass_p95_ms": 50,
          "warn_p95_ms": null,
          "breach_p95_ms": 400
        },
        {
          "id": "PERF-PROD-06-WEBKIT",
          "operation": "ui.response",
          "milestone": "paint",
          "source": "unknown",
          "kinds": [
            "view"
          ],
          "pass_p95_ms": 50,
          "warn_p95_ms": null,
          "breach_p95_ms": 300
        }
      ]
    },
    {
      "population": {
        "surface": "tablet",
        "engine": "webkit"
      },
      "duration_slos": [
        {
          "id": "PERF-PROD-01-WEBKIT",
          "operation": "session.switch",
          "milestone": "shell",
          "source": "memory",
          "pass_p95_ms": 33,
          "warn_p95_ms": null,
          "breach_p95_ms": 200
        },
        {
          "id": "PERF-PROD-01-WEBKIT",
          "operation": "session.switch",
          "milestone": "shell",
          "source": "replica",
          "pass_p95_ms": 33,
          "warn_p95_ms": null,
          "breach_p95_ms": 75
        },
        {
          "id": "PERF-PROD-01-WEBKIT",
          "operation": "session.switch",
          "milestone": "first_screen",
          "source": "memory",
          "pass_p95_ms": 100,
          "warn_p95_ms": null,
          "breach_p95_ms": 150
        },
        {
          "id": "PERF-PROD-01-WEBKIT",
          "operation": "session.switch",
          "milestone": "first_screen",
          "source": "replica",
          "pass_p95_ms": 100,
          "warn_p95_ms": null,
          "breach_p95_ms": 200
        },
        {
          "id": "PERF-PROD-02-WEBKIT",
          "operation": "transcript.scrollback",
          "milestone": "end",
          "source": "unknown",
          "pass_p95_ms": 400,
          "warn_p95_ms": null,
          "breach_p95_ms": 500
        },
        {
          "id": "PERF-PROD-02-WEBKIT",
          "operation": "transcript.scrollback",
          "milestone": "mount_wait",
          "source": "unknown",
          "pass_p95_ms": 100,
          "warn_p95_ms": null,
          "breach_p95_ms": 200
        },
        {
          "id": "PERF-PROD-05-WEBKIT",
          "operation": "main_thread_stall",
          "milestone": "active",
          "source": "unknown",
          "pass_p95_ms": 50,
          "warn_p95_ms": null,
          "breach_p95_ms": 200,
          "recurring_over_ms": 500,
          "recurring_count": 2
        },
        {
          "id": "PERF-PROD-06-WEBKIT",
          "operation": "ui.response",
          "milestone": "paint",
          "source": "unknown",
          "kinds": [
            "overlay"
          ],
          "pass_p95_ms": 50,
          "warn_p95_ms": null,
          "breach_p95_ms": 400
        },
        {
          "id": "PERF-PROD-06-WEBKIT",
          "operation": "ui.response",
          "milestone": "paint",
          "source": "unknown",
          "kinds": [
            "view"
          ],
          "pass_p95_ms": 50,
          "warn_p95_ms": null,
          "breach_p95_ms": 300
        }
      ]
    }
  ],
  "build_comparison": {
    "window_days": 7,
    "over_ms": [
      200,
      250,
      500
    ],
    "min_samples": 20,
    "min_baseline_samples": 100,
    "min_baseline_builds": 3,
    "min_over_samples": 5,
    "min_share_increase": 0.03,
    "min_share_ratio": 2,
    "max_p_value": 0.0001,
    "repeated_milestones": [
      "main_thread_stall/context",
      "main_thread_stall/end",
      "main_thread_stall/observed",
      "transcript.stream/end",
      "ui.response/end"
    ]
  }
} as const;
export default budgets;
