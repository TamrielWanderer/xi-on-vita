/*
 * The C ABI of an account provider. See docs/provider.md.
 *
 * All strings are UTF-8. Calls return JSON. The launcher may call
 * xi_provider_call from any thread, several at once.
 */
#ifndef XI_PROVIDER_H
#define XI_PROVIDER_H

#include <stdint.h>

#define XI_PROVIDER_ABI 1

struct XiHost {
	uint32_t abi;
	void *ctx;
	/* Sends {"event": ..., "data": <json>} to the window. */
	void (*emit)(void *ctx, const char *event, const char *json);
	/* Returns a string to free with free_str, or NULL. */
	char *(*secret_get)(void *ctx, const char *key);
	int (*secret_set)(void *ctx, const char *key, const char *value);
	void (*secret_delete)(void *ctx, const char *key);
	void (*free_str)(char *s);
	/* A yes/no question for the user. Returns 1 for Yes. */
	int (*confirm)(void *ctx, const char *title, const char *message);
	const char *config_dir;
	const char *cache_dir;
	const char *log_dir;
	const char *resource_dir;
};

/* 0 on success. The host and its strings outlive the provider. */
int xi_provider_init(const struct XiHost *host);

/* Static JSON, valid until xi_provider_shutdown. */
const char *xi_provider_manifest(void);

/* Returns {"ok": ...} or {"err": "..."}. Free with xi_provider_free. */
char *xi_provider_call(const char *method, const char *args_json);
void xi_provider_free(char *s);

void xi_provider_shutdown(void);

#endif
