/*
 * Thread-local storage on the PS Vita.
 *
 * VitaSDK's GCC emulates thread-local variables: each access calls
 * __emutls_get_address. Its own version gave every thread the same copy on
 * a console (vita_plat_test.c), and the runtime keeps each guest thread's
 * state in such variables. This one keeps a copy per thread under a pthread
 * key. Linked ahead of libgcc, it replaces libgcc's.
 */
#include <malloc.h>
#include <pthread.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

/* GCC's layout (libgcc/emutls.c). */
struct emutls_object {
	unsigned int size;
	unsigned int align;
	union {
		uintptr_t offset; /* 1 + the variable's index, 0 before use */
		void *ptr;
	} loc;
	void *templ;
};

struct emutls_array {
	uintptr_t n;
	void *data[];
};

static pthread_key_t g_key;
static pthread_once_t g_once = PTHREAD_ONCE_INIT;
static pthread_mutex_t g_lock = PTHREAD_MUTEX_INITIALIZER;
static uintptr_t g_count;

static void thread_end(void *p)
{
	struct emutls_array *a = (struct emutls_array *)p;

	for (uintptr_t i = 0; i < a->n; ++i)
		free(a->data[i]);
	free(a);
}

static void key_init(void)
{
	pthread_key_create(&g_key, thread_end);
}

static uintptr_t index_of(struct emutls_object *obj)
{
	uintptr_t off = __atomic_load_n(&obj->loc.offset, __ATOMIC_ACQUIRE);

	if (off)
		return off;
	pthread_once(&g_once, key_init);
	pthread_mutex_lock(&g_lock);
	off = obj->loc.offset;
	if (!off) {
		off = ++g_count;
		__atomic_store_n(&obj->loc.offset, off, __ATOMIC_RELEASE);
	}
	pthread_mutex_unlock(&g_lock);
	return off;
}

void *__emutls_get_address(struct emutls_object *obj)
{
	uintptr_t off = index_of(obj);
	struct emutls_array *a =
		(struct emutls_array *)pthread_getspecific(g_key);
	void *p;

	if (!a || a->n < off) {
		uintptr_t old = a ? a->n : 0, n = off + 32;

		a = (struct emutls_array *)realloc(
			a, sizeof *a + n * sizeof(void *));
		if (!a)
			abort();
		memset(a->data + old, 0, (n - old) * sizeof(void *));
		a->n = n;
		pthread_setspecific(g_key, a);
	}
	p = a->data[off - 1];
	if (!p) {
		p = memalign(obj->align < 8 ? 8 : obj->align,
			     obj->size ? obj->size : 1);
		if (!p)
			abort();
		if (obj->templ)
			memcpy(p, obj->templ, obj->size);
		else
			memset(p, 0, obj->size);
		a->data[off - 1] = p;
	}
	return p;
}

void __emutls_register_common(struct emutls_object *obj, unsigned int size,
			      unsigned int align, void *templ)
{
	if (obj->size < size) {
		obj->size = size;
		obj->templ = NULL;
	}
	if (obj->align < align)
		obj->align = align;
	if (templ && size == obj->size)
		obj->templ = templ;
}
