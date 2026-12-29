const unsigned vectors[2] __attribute__((section(".isr_vector"), used)) = {0x20001000u, 0x08000101u};
const char banner[] = "stflash elf test";
unsigned counter = 0x11223344u;          /* .data: runs in RAM, stored in flash */
unsigned char table[5] = {1, 2, 3, 4, 5};
unsigned zeroed[16];                     /* .bss: not in the image */
__attribute__((aligned(64))) const unsigned aligned_word = 0xCAFEF00Du; /* leaves a gap */
int main(void) { zeroed[0] = counter + table[1] + banner[0] + aligned_word; for (;;) {} }
void Reset_Handler(void) { main(); }
