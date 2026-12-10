/*
 * What mbedtls needs from the platform on the PS Vita
 * (platforms/vita/mbedtls_config.h): a millisecond clock and an entropy
 * source. mbedtls is the TLS for the LandSandBoat sign-in
 * (host/signin/lsb_login.c).
 */
#include <psp2/kernel/processmgr.h>
#include <psp2/kernel/rng.h>

#include "mbedtls/platform.h"
#include "mbedtls/platform_time.h"

#define RNG_MAX 64u /* most bytes one sceKernelGetRandomNumber call gives */

mbedtls_ms_time_t mbedtls_ms_time(void)
{
	return (mbedtls_ms_time_t)(sceKernelGetProcessTimeWide() / 1000);
}

int mbedtls_platform_get_entropy(psa_driver_get_entropy_flags_t flags,
				 size_t *estimate_bits, unsigned char *output,
				 size_t output_size)
{
	(void)flags;
	for (size_t done = 0; done < output_size;) {
		size_t n = output_size - done;

		if (n > RNG_MAX)
			n = RNG_MAX;
		if (sceKernelGetRandomNumber(output + done, n) < 0)
			return -1;
		done += n;
	}
	*estimate_bits = 8 * output_size;
	return 0;
}
