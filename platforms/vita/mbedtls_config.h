/*
 * TF-PSA-Crypto's user configuration for the PS Vita build
 * (TF_PSA_CRYPTO_USER_CONFIG_FILE, set by tools/build_vita.py for mbedtls
 * and the code that includes its headers). The Vita is neither Unix nor
 * Windows, so time and entropy come from platforms/vita/tls_vita.c.
 *
 * Also mbedtls' own user configuration (MBEDTLS_USER_CONFIG_FILE). Its socket
 * module is Unix's or Windows', so host/signin/lsb_login.c passes its own
 * socket calls (mbedtls_ssl_set_bio).
 */
#undef MBEDTLS_NET_C
#undef MBEDTLS_PSA_BUILTIN_GET_ENTROPY
#define MBEDTLS_PSA_DRIVER_GET_ENTROPY
#define MBEDTLS_PLATFORM_MS_TIME_ALT
